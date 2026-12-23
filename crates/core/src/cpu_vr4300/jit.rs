//! VR4300 recompiler: native code for blocks of the block engine
//! (`block.rs`), generated with Cranelift.
//!
//! A compiled block is a function `fn(cpu, end) -> steps` that runs the
//! block from its first instruction and returns the number of instructions
//! it executed. It does exactly what [`Vr4300::run_block`]'s interpreter
//! loop does:
//!
//! - Integer ALU instructions, branches, jumps and loads/stores that hit
//!   the data cache in KSEG0 are compiled to native code. General purpose
//!   registers stay in the `Vr4300` struct (loaded and stored per
//!   instruction), which keeps Cranelift's compile time linear.
//! - Every other instruction (other memory accesses, multiply/divide,
//!   COP0/COP1, traps, instructions that can overflow) calls back into
//!   [`Vr4300::block_instr`] with the pipeline state the interpreter would
//!   have, so their semantics, exceptions and bus timing are shared.
//! - The block stops at the first instruction that reaches the cycle limit
//!   `end`, after a branch-likely that is not taken, and wherever the
//!   interpreter loop would stop. At every exit the pipeline state (PC,
//!   delay slot, current instruction) is stored as [`Vr4300::step`] leaves
//!   it.
//!
//! Blocks are compiled on a background thread, in batches; until a block's
//! code arrives the block engine interprets it, so emulation results do not
//! depend on when compilation finishes. Compiled code is cached by block
//! address and content, so code that is evicted from the instruction cache
//! and refilled unchanged is compiled only once.

use super::block::{is_branch, BlockRun, Blocks};
use super::cache::{DCache, DLine};
use super::{Vr4300, Vr4300Bus};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{
    types, AbiParam, FuncRef, InstBuilder, MemFlagsData, Signature, Value,
};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use std::collections::HashMap;
use std::mem::offset_of;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Compiled block: `(cpu, end) -> instructions executed`.
pub(crate) type JitFn = unsafe extern "C" fn(*mut u8, u64) -> u32;

/// Compiled blocks kept before the code cache is flushed.
const MAX_CODE: usize = 1 << 16;

/// Generated code that triggers a flush.
const CODE_LIMIT: usize = 64 << 20;

/// Field offsets of `Vr4300<B>` for the bus type the code was built for.
#[derive(Clone, Copy)]
struct Offsets {
    gpr: i32,
    hi: i32,
    lo: i32,
    pc: i32,
    next_pc: i32,
    next_in_delay: i32,
    cur_pc: i32,
    cur_in_delay: i32,
    cycles: i32,
    /// `dcache.lines` (pointer to the line array).
    dlines: i32,
    dline_size: i64,
    dline_tag: i32,
    dline_valid: i32,
    dline_dirty: i32,
    dline_bytes: i32,
    /// `blocks.run.exit_kind`, `.taken`, `.target`.
    exit_kind: i32,
    exit_taken: i32,
    exit_target: i32,
}

/// Returned with the step count when the interpreter already stored the
/// pipeline state (exit after a helper).
pub(crate) const STATE_STORED: u32 = 0x100;

/// Pipeline state at a native exit (`BlockRun::exit_kind`), rebuilt by
/// `Vr4300::native_exit`.
pub(crate) const EXIT_LINEAR: u8 = 0;
pub(crate) const EXIT_DELAY: u8 = 1;
pub(crate) const EXIT_BRANCH: u8 = 2;
pub(crate) const EXIT_LIKELY: u8 = 3;

/// Instruction the recompiler leaves to [`Vr4300::block_instr`].
///
/// SAFETY: `cpu` is the `Vr4300<B>` that called the compiled block, not
/// otherwise borrowed while compiled code runs.
unsafe extern "C" fn helper<B: Vr4300Bus>(cpu: *mut u8, w: u32, k: u32) -> u32 {
    let cpu = &mut *cpu.cast::<Vr4300<B>>();
    cpu.block_instr(w, k) as u32
}

/// Request to the compiler thread.
enum Request {
    Compile {
        gen: u32,
        addr: u32,
        words: Box<[u32]>,
    },
    /// Forget all code (the client already dropped every pointer to it).
    Reset { gen: u32 },
}

/// Result from the compiler thread.
struct Compiled {
    gen: u32,
    addr: u32,
    words: Box<[u32]>,
    f: Option<JitFn>,
    bytes: usize,
}

/// What is known about the code of a block.
#[derive(Clone, Copy)]
pub(crate) enum Code {
    /// Being compiled.
    Requested,
    /// Compiled (`None`: it cannot be).
    Done(Option<JitFn>),
}

/// Recompiler client, owned by the block engine. Compilation runs on a
/// background thread so the emulation never waits for it: a block runs in
/// the block interpreter until its code arrives, which gives identical
/// results, only slower.
pub(crate) struct Jit {
    tx: Sender<Request>,
    rx: Receiver<Compiled>,
    /// Code generation: results of an older one are stale.
    gen: u32,
    /// Requests not answered yet.
    pending: usize,
    /// Code by block address and content.
    code: HashMap<(u32, Box<[u32]>), Code>,
    /// Bytes of code generated in this generation.
    code_bytes: usize,
}

impl Jit {
    /// Start the recompiler for CPU type `Vr4300<B>`.
    pub(crate) fn new<B: Vr4300Bus>() -> Option<Self> {
        let off = Offsets::of::<B>();
        let helper = helper::<B> as *const u8 as usize;
        // Check the host before starting a thread for it.
        Compiler::new(off, helper)?;
        let (tx, wrx) = channel::<Request>();
        let (wtx, rx) = channel::<Compiled>();
        std::thread::Builder::new()
            .name("vr4300-jit".into())
            .spawn(move || compiler_thread(off, helper, wrx, wtx))
            .ok()?;
        Some(Self {
            tx,
            rx,
            gen: 0,
            pending: 0,
            code: HashMap::new(),
            code_bytes: 0,
        })
    }

    /// Code of a block, if it has been requested before.
    pub(crate) fn lookup(&self, addr: u32, words: &[u32]) -> Option<Code> {
        // TODO: Avoid the allocation (hash by borrowed key).
        self.code.get(&(addr, words.into())).copied()
    }

    /// Ask for a block to be compiled.
    pub(crate) fn request(&mut self, addr: u32, words: &[u32]) {
        let r = Request::Compile {
            gen: self.gen,
            addr,
            words: words.into(),
        };
        if self.tx.send(r).is_ok() {
            self.pending += 1;
            self.code.insert((addr, words.into()), Code::Requested);
        }
    }

    /// Requests not answered yet.
    #[inline(always)]
    pub(crate) fn pending(&self) -> bool {
        self.pending != 0
    }

    /// Collect finished code: calls `install(addr, words, f)` for each
    /// block compiled since the last call. With `wait`, waits until every
    /// request is answered (tests).
    pub(crate) fn collect(
        &mut self,
        wait: bool,
        mut install: impl FnMut(u32, &[u32], Option<JitFn>),
    ) {
        loop {
            let c = if wait && self.pending != 0 {
                match self.rx.recv() {
                    Ok(c) => c,
                    Err(_) => break,
                }
            } else {
                match self.rx.try_recv() {
                    Ok(c) => c,
                    Err(_) => break,
                }
            };
            if c.gen != self.gen {
                continue;
            }
            self.pending -= 1;
            self.code_bytes += c.bytes;
            install(c.addr, &c.words, c.f);
            self.code.insert((c.addr, c.words), Code::Done(c.f));
        }
    }

    /// True when the code memory is full; the owner must then drop every
    /// reference to compiled code and call [`Self::reset`].
    pub(crate) fn full(&self) -> bool {
        self.code.len() >= MAX_CODE || self.code_bytes >= CODE_LIMIT
    }

    /// Free all compiled code. The caller must hold no pointer to it.
    pub(crate) fn reset(&mut self) {
        self.gen = self.gen.wrapping_add(1);
        self.code.clear();
        self.code_bytes = 0;
        self.pending = 0;
        let _ = self.tx.send(Request::Reset { gen: self.gen });
    }
}

/// Compiler thread: compiles requests in batches (one code memory
/// finalization per batch) until the client goes away.
fn compiler_thread(off: Offsets, helper: usize, rx: Receiver<Request>, tx: Sender<Compiled>) {
    let Some(mut c) = Compiler::new(off, helper) else {
        return;
    };
    let mut gen = 0;
    let mut batch = Vec::new();
    while let Ok(first) = rx.recv() {
        let mut reqs = vec![first];
        reqs.extend(rx.try_iter());
        for r in reqs {
            match r {
                Request::Reset { gen: g } => {
                    batch.clear();
                    gen = g;
                    // Dropping the old compiler frees its code.
                    c = match Compiler::new(off, helper) {
                        Some(c) => c,
                        None => return,
                    };
                }
                Request::Compile {
                    gen: g,
                    addr,
                    words,
                } if g == gen => {
                    let id = c.compile(addr, &words);
                    batch.push((addr, words, id));
                }
                Request::Compile { .. } => {}
            }
        }
        let ok = c.module.as_mut().unwrap().finalize_definitions().is_ok();
        for (addr, words, id) in batch.drain(..) {
            let f = id.filter(|_| ok).map(|(id, _)| {
                let p = c.module.as_ref().unwrap().get_finalized_function(id);
                // SAFETY: `p` is a finalized function with signature `JitFn`.
                unsafe { std::mem::transmute::<*const u8, JitFn>(p) }
            });
            let bytes = id.map_or(0, |(_, b)| b);
            let done = Compiled {
                gen,
                addr,
                words,
                f,
                bytes,
            };
            if tx.send(done).is_err() {
                return;
            }
        }
    }
}

/// Cranelift module and codegen state (compiler thread only).
struct Compiler {
    module: Option<JITModule>,
    fctx: FunctionBuilderContext,
    helper: FuncId,
    off: Offsets,
}

impl Drop for Compiler {
    fn drop(&mut self) {
        if let Some(m) = self.module.take() {
            // SAFETY: the client dropped every pointer to this code before
            // asking for a reset, or is gone.
            unsafe { m.free_memory() };
        }
    }
}

impl Compiler {
    fn new(off: Offsets, helper: usize) -> Option<Self> {
        let mut flags = settings::builder();
        // Blocks are short and straight-line: Cranelift's optimizer gains
        // nothing measurable on them but costs a third of the compile time.
        flags.set("opt_level", "none").ok()?;
        flags.set("use_colocated_libcalls", "false").ok()?;
        flags.set("is_pic", "false").ok()?;
        flags.set("enable_verifier", "false").ok()?;
        let isa = cranelift_native::builder()
            .ok()?
            .finish(settings::Flags::new(flags))
            .ok()?;
        let mut jb = JITBuilder::with_isa(isa, default_libcall_names());
        jb.symbol("vr4300_helper", helper as *const u8);
        let mut module = JITModule::new(jb);
        let ptr = module.target_config().pointer_type();
        let mut sig = Signature::new(module.isa().default_call_conv());
        sig.params.push(AbiParam::new(ptr));
        sig.params.push(AbiParam::new(types::I32));
        sig.params.push(AbiParam::new(types::I32));
        sig.returns.push(AbiParam::new(types::I32));
        let helper = module
            .declare_function("vr4300_helper", Linkage::Import, &sig)
            .ok()?;
        Some(Self {
            module: Some(module),
            fctx: FunctionBuilderContext::new(),
            helper,
            off,
        })
    }

    /// Compile one block (not finalized yet). Returns its id and code size.
    fn compile(&mut self, key: u32, words: &[u32]) -> Option<(FuncId, usize)> {
        let module = self.module.as_mut()?;
        let ptr = module.target_config().pointer_type();
        let mut sig = Signature::new(module.isa().default_call_conv());
        sig.params.push(AbiParam::new(ptr));
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I32));
        let id = module.declare_anonymous_function(&sig).ok()?;
        let fcfg = module.target_config();
        let mut ctx = module.make_context();
        ctx.func.signature = sig;
        {
            let mut fb = FunctionBuilder::new(&mut ctx.func, &mut self.fctx);
            let helper = module.declare_func_in_func(self.helper, fb.func);
            let cyc = fb.declare_var(types::I64);
            let taken = fb.declare_var(types::I8);
            let target = fb.declare_var(types::I64);
            let mut g = Gen {
                fb,
                off: self.off,
                helper,
                cpu: Value::from_u32(0),
                end: Value::from_u32(0),
                cyc,
                taken,
                target,
            };
            g.build(key, words);
            g.fb.finalize(fcfg);
        }
        module.define_function(id, &mut ctx).ok()?;
        let bytes = ctx
            .compiled_code()
            .map_or(0, |c| c.code_buffer().len() + 64);
        module.clear_context(&mut ctx);
        Some((id, bytes))
    }
}

impl Offsets {
    fn of<B: Vr4300Bus>() -> Self {
        let run = offset_of!(Vr4300<B>, blocks) + offset_of!(Blocks, run);
        Offsets {
            gpr: offset_of!(Vr4300<B>, gpr) as i32,
            hi: offset_of!(Vr4300<B>, hi) as i32,
            lo: offset_of!(Vr4300<B>, lo) as i32,
            pc: offset_of!(Vr4300<B>, pc) as i32,
            next_pc: offset_of!(Vr4300<B>, next_pc) as i32,
            next_in_delay: offset_of!(Vr4300<B>, next_in_delay) as i32,
            cur_pc: offset_of!(Vr4300<B>, cur_pc) as i32,
            cur_in_delay: offset_of!(Vr4300<B>, cur_in_delay) as i32,
            cycles: offset_of!(Vr4300<B>, cycles) as i32,
            dlines: (offset_of!(Vr4300<B>, dcache) + offset_of!(DCache, lines)) as i32,
            dline_size: std::mem::size_of::<DLine>() as i64,
            dline_tag: offset_of!(DLine, tag) as i32,
            dline_valid: offset_of!(DLine, valid) as i32,
            dline_dirty: offset_of!(DLine, dirty) as i32,
            dline_bytes: offset_of!(DLine, bytes) as i32,
            exit_kind: (run + offset_of!(BlockRun, exit_kind)) as i32,
            exit_taken: (run + offset_of!(BlockRun, taken)) as i32,
            exit_target: (run + offset_of!(BlockRun, target)) as i32,
        }
    }
}

#[inline(always)]
fn rs(i: u32) -> usize {
    ((i >> 21) & 31) as usize
}
#[inline(always)]
fn rt(i: u32) -> usize {
    ((i >> 16) & 31) as usize
}
#[inline(always)]
fn rd(i: u32) -> usize {
    ((i >> 11) & 31) as usize
}
#[inline(always)]
fn sa(i: u32) -> i64 {
    ((i >> 6) & 31) as i64
}
#[inline(always)]
fn simm(i: u32) -> i64 {
    i as i16 as i64
}

/// Loads and stores with a native data cache fast path: (size in bytes,
/// is a store, sign-extend the loaded value).
fn mem_access(w: u32) -> Option<(u8, bool, bool)> {
    Some(match w >> 26 {
        0x20 => (1, false, true),
        0x21 => (2, false, true),
        0x23 => (4, false, true),
        0x24 => (1, false, false),
        0x25 => (2, false, false),
        0x27 => (4, false, false),
        0x37 => (8, false, false),
        0x28 => (1, true, false),
        0x29 => (2, true, false),
        0x2B => (4, true, false),
        0x3F => (8, true, false),
        _ => return None,
    })
}

/// Branch kinds compiled natively.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Branch {
    /// Not a branch.
    None,
    /// Conditional branch (`likely`: nullifies the delay slot when not taken).
    Cond { likely: bool },
    /// J/JAL/JR/JALR.
    Jump,
}

/// Whether instruction `w` is compiled natively, and what kind of branch it
/// is.
fn native(w: u32) -> Option<Branch> {
    let b = match w >> 26 {
        0x00 => match w & 0x3F {
            0x08 | 0x09 => Branch::Jump,
            0x00 | 0x02..=0x04 | 0x06 | 0x07 | 0x0F | 0x10..=0x14 | 0x16 | 0x17 => Branch::None,
            0x21 | 0x23..=0x27 | 0x2A | 0x2B | 0x2D | 0x2F => Branch::None,
            0x38 | 0x3A..=0x3C | 0x3E | 0x3F => Branch::None,
            _ => return None,
        },
        0x01 => match rt(w) {
            0x00 | 0x01 | 0x10 | 0x11 => Branch::Cond { likely: false },
            0x02 | 0x03 | 0x12 | 0x13 => Branch::Cond { likely: true },
            _ => return None,
        },
        0x02 | 0x03 => Branch::Jump,
        0x04..=0x07 => Branch::Cond { likely: false },
        0x14..=0x17 => Branch::Cond { likely: true },
        0x09..=0x0F | 0x19 => Branch::None,
        _ if mem_access(w).is_some() => Branch::None,
        _ => return None,
    };
    Some(b)
}

struct Gen<'a> {
    fb: FunctionBuilder<'a>,
    off: Offsets,
    helper: FuncRef,
    cpu: Value,
    end: Value,
    cyc: Variable,
    taken: Variable,
    target: Variable,
}

/// Pipeline state to store at an exit or before a helper.
#[derive(Clone, Copy)]
enum State {
    /// Before or after instruction at `a` outside a delay slot, no branch
    /// pending: pc = a + 4.
    Linear { a: u64 },
    /// Instruction at `a` in the delay slot of the branch before it:
    /// pc = taken ? target : a + 4.
    Delay { a: u64 },
    /// After branch at `a` (not in a delay slot).
    AfterBranch { a: u64, likely: bool },
}

impl Gen<'_> {
    fn mf() -> MemFlagsData {
        MemFlagsData::trusted()
    }

    fn store64(&mut self, v: Value, off: i32) {
        self.fb.ins().store(Self::mf(), v, self.cpu, off);
    }

    fn store_const64(&mut self, v: u64, off: i32) {
        let c = self.fb.ins().iconst(types::I64, v as i64);
        self.store64(c, off);
    }

    fn store_bool(&mut self, v: bool, off: i32) {
        let c = self.fb.ins().iconst(types::I8, v as i64);
        self.fb.ins().store(Self::mf(), c, self.cpu, off);
    }

    /// Register value. Registers live in memory (`Vr4300::gpr`): blocks
    /// are short, and keeping them in host registers would need a write
    /// back at every exit, which makes compile time grow with the square of
    /// the block length.
    fn get(&mut self, r: usize) -> Value {
        if r == 0 {
            return self.fb.ins().iconst(types::I64, 0);
        }
        self.fb.ins().load(
            types::I64,
            Self::mf(),
            self.cpu,
            self.off.gpr + 8 * r as i32,
        )
    }

    fn set(&mut self, r: usize, v: Value) {
        if r != 0 {
            self.store64(v, self.off.gpr + 8 * r as i32);
        }
    }

    fn set_const(&mut self, r: usize, v: u64) {
        let c = self.fb.ins().iconst(types::I64, v as i64);
        self.set(r, c);
    }

    fn store_state(&mut self, st: State) {
        let o = self.off;
        let cyc = self.fb.use_var(self.cyc);
        self.store64(cyc, o.cycles);
        match st {
            State::Linear { a } => {
                self.store_const64(a, o.cur_pc);
                self.store_bool(false, o.cur_in_delay);
                self.store_const64(a.wrapping_add(4), o.pc);
                self.store_const64(a.wrapping_add(8), o.next_pc);
                self.store_bool(false, o.next_in_delay);
            }
            State::Delay { a } => {
                self.store_const64(a, o.cur_pc);
                self.store_bool(true, o.cur_in_delay);
                let taken = self.fb.use_var(self.taken);
                let target = self.fb.use_var(self.target);
                let seq = self.fb.ins().iconst(types::I64, a.wrapping_add(4) as i64);
                let pc = self.fb.ins().select(taken, target, seq);
                self.store64(pc, o.pc);
                let next = self.fb.ins().iadd_imm_s(pc, 4);
                self.store64(next, o.next_pc);
                self.store_bool(false, o.next_in_delay);
            }
            State::AfterBranch { a, likely } => {
                self.store_const64(a, o.cur_pc);
                self.store_bool(false, o.cur_in_delay);
                let taken = self.fb.use_var(self.taken);
                let target = self.fb.use_var(self.target);
                let a4 = self.fb.ins().iconst(types::I64, a.wrapping_add(4) as i64);
                let a8 = self.fb.ins().iconst(types::I64, a.wrapping_add(8) as i64);
                if likely {
                    // Not taken: the delay slot is skipped.
                    let a12 = self.fb.ins().iconst(types::I64, a.wrapping_add(12) as i64);
                    let pc = self.fb.ins().select(taken, a4, a8);
                    let next = self.fb.ins().select(taken, target, a12);
                    self.store64(pc, o.pc);
                    self.store64(next, o.next_pc);
                    self.fb
                        .ins()
                        .store(Self::mf(), taken, self.cpu, o.next_in_delay);
                } else {
                    let next = self.fb.ins().select(taken, target, a8);
                    self.store64(a4, o.pc);
                    self.store64(next, o.next_pc);
                    self.store_bool(true, o.next_in_delay);
                }
            }
        }
    }

    /// Leave the block with `st`, returning `steps`. Only the cycle count
    /// and what the block engine needs to rebuild the pipeline state are
    /// stored (see `Vr4300::native_exit`).
    fn exit(&mut self, st: State, steps: u32) {
        let o = self.off;
        let cyc = self.fb.use_var(self.cyc);
        self.store64(cyc, o.cycles);
        let kind = match st {
            State::Linear { .. } => EXIT_LINEAR,
            State::Delay { .. } => EXIT_DELAY,
            State::AfterBranch { likely: false, .. } => EXIT_BRANCH,
            State::AfterBranch { likely: true, .. } => EXIT_LIKELY,
        };
        let kv = self.fb.ins().iconst(types::I8, kind as i64);
        self.fb.ins().store(Self::mf(), kv, self.cpu, o.exit_kind);
        if kind != EXIT_LINEAR {
            let taken = self.fb.use_var(self.taken);
            let target = self.fb.use_var(self.target);
            self.fb
                .ins()
                .store(Self::mf(), taken, self.cpu, o.exit_taken);
            self.store64(target, o.exit_target);
        }
        let v = self.fb.ins().iconst(types::I32, steps as i64);
        self.fb.ins().return_(&[v]);
    }

    /// Exit with `st` when `cond` holds, else continue.
    fn exit_if(&mut self, cond: Value, st: State, steps: u32) {
        let out = self.fb.create_block();
        let cont = self.fb.create_block();
        self.fb.ins().brif(cond, out, &[], cont, &[]);
        self.fb.switch_to_block(out);
        self.exit(st, steps);
        self.fb.switch_to_block(cont);
    }

    fn build(&mut self, key: u32, words: &[u32]) {
        let entry = self.fb.create_block();
        self.fb.append_block_params_for_function_params(entry);
        self.fb.switch_to_block(entry);
        self.cpu = self.fb.block_params(entry)[0];
        self.end = self.fb.block_params(entry)[1];
        let c = self
            .fb
            .ins()
            .load(types::I64, Self::mf(), self.cpu, self.off.cycles);
        self.fb.def_var(self.cyc, c);
        let z8 = self.fb.ins().iconst(types::I8, 0);
        self.fb.def_var(self.taken, z8);
        let z64 = self.fb.ins().iconst(types::I64, 0);
        self.fb.def_var(self.target, z64);

        let base = key as i32 as i64 as u64;
        let n = words.len();
        // Natively compiled branch before the current instruction (which
        // is then its delay slot).
        let mut prev: Option<Branch> = None;
        for (k, &w) in words.iter().enumerate() {
            let a = base.wrapping_add(4 * k as u64);
            let steps = k as u32 + 1;
            let c = self.fb.use_var(self.cyc);
            let c = self.fb.ins().iadd_imm_s(c, 1);
            self.fb.def_var(self.cyc, c);
            let delay = prev.is_some();
            // The block goes on after the delay slot of a conditional
            // branch that is not taken (see `block::continues`).
            let cond_delay = prev == Some(Branch::Cond { likely: false });
            let last = k + 1 == n;
            let kind = native(w).filter(|b| !(delay && *b != Branch::None));
            let before = if delay {
                State::Delay { a }
            } else {
                State::Linear { a }
            };

            match kind {
                Some(br) => {
                    if let Some(m) = mem_access(w) {
                        self.mem(w, m, before, k as u32);
                    } else {
                        self.op(w, a);
                    }
                    let after = match br {
                        Branch::None => before,
                        Branch::Cond { likely } => State::AfterBranch { a, likely },
                        Branch::Jump => State::AfterBranch { a, likely: false },
                    };
                    if (delay && !cond_delay) || last {
                        self.exit(after, steps);
                        break;
                    }
                    if cond_delay {
                        let taken = self.fb.use_var(self.taken);
                        self.exit_if(taken, after, steps);
                    }
                    if let Branch::Cond { likely: true } = br {
                        let taken = self.fb.use_var(self.taken);
                        let not = self.fb.ins().icmp_imm_s(IntCC::Equal, taken, 0);
                        self.exit_if(not, after, steps);
                    }
                    let c = self.fb.use_var(self.cyc);
                    let out = self
                        .fb
                        .ins()
                        .icmp(IntCC::UnsignedGreaterThanOrEqual, c, self.end);
                    self.exit_if(out, after, steps);
                    prev = (br != Branch::None).then_some(br);
                }
                None => {
                    // Interpreter state before the instruction, then the
                    // shared implementation; it stops the block when the
                    // interpreter loop would.
                    self.store_state(before);
                    let wv = self.fb.ins().iconst(types::I32, w as i32 as i64);
                    let kv = self.fb.ins().iconst(types::I32, k as i64);
                    let call = self.fb.ins().call(self.helper, &[self.cpu, wv, kv]);
                    let r = self.fb.inst_results(call)[0];
                    let c = self
                        .fb
                        .ins()
                        .load(types::I64, Self::mf(), self.cpu, self.off.cycles);
                    self.fb.def_var(self.cyc, c);
                    let ret = self.fb.create_block();
                    let forced = (delay && !cond_delay) || last || is_branch(w);
                    if forced {
                        self.fb.ins().jump(ret, &[]);
                    } else {
                        let cont = self.fb.create_block();
                        let out =
                            self.fb
                                .ins()
                                .icmp(IntCC::UnsignedGreaterThanOrEqual, c, self.end);
                        let r = self.fb.ins().icmp_imm_s(IntCC::NotEqual, r, 0);
                        let stop = self.fb.ins().bor(out, r);
                        self.fb.ins().brif(stop, ret, &[], cont, &[]);
                        self.fb.switch_to_block(ret);
                        let v = self
                            .fb
                            .ins()
                            .iconst(types::I32, (steps | STATE_STORED) as i64);
                        self.fb.ins().return_(&[v]);
                        self.fb.switch_to_block(cont);
                        prev = None;
                        continue;
                    }
                    self.fb.switch_to_block(ret);
                    let v = self
                        .fb
                        .ins()
                        .iconst(types::I32, (steps | STATE_STORED) as i64);
                    self.fb.ins().return_(&[v]);
                    break;
                }
            }
        }
        self.fb.seal_all_blocks();
    }

    /// Load or store with a native path for a KSEG0 data cache hit; any
    /// other case goes through the interpreter (`before` is the pipeline
    /// state for it, `k` the instruction index).
    fn mem(&mut self, w: u32, (size, store, signed): (u8, bool, bool), before: State, k: u32) {
        let o = self.off;
        let (s, t) = (rs(w), rt(w));
        let base = self.get(s);
        let vaddr = self.fb.ins().iadd_imm_s(base, simm(w));
        let value = if store { Some(self.get(t)) } else { None };
        let probe = self.fb.create_block();
        let fast = self.fb.create_block();
        let slow = self.fb.create_block();
        let merge = self.fb.create_block();

        // KSEG0 (cached in kernel mode, checked at block entry) and aligned.
        let off = self.fb.ins().iadd_imm_s(vaddr, 0x8000_0000);
        let inrange = self
            .fb
            .ins()
            .icmp_imm_s(IntCC::UnsignedLessThan, off, 0x2000_0000);
        let mis = self.fb.ins().band_imm_s(vaddr, size as i64 - 1);
        let aligned = self.fb.ins().icmp_imm_s(IntCC::Equal, mis, 0);
        let ok = self.fb.ins().band(inrange, aligned);
        self.fb.ins().brif(ok, probe, &[], slow, &[]);

        // Data cache line for the address, and hit check.
        self.fb.switch_to_block(probe);
        let lines = self
            .fb
            .ins()
            .load(types::I64, Self::mf(), self.cpu, o.dlines);
        let idx = self.fb.ins().ushr_imm_s(vaddr, 4);
        let idx = self.fb.ins().band_imm_s(idx, 0x1FF);
        let idx = self.fb.ins().imul_imm_s(idx, o.dline_size);
        let lp = self.fb.ins().iadd(lines, idx);
        let tag = self.fb.ins().load(types::I32, Self::mf(), lp, o.dline_tag);
        let valid = self.fb.ins().load(types::I8, Self::mf(), lp, o.dline_valid);
        let p32 = self.fb.ins().ireduce(types::I32, off);
        let ptag = self.fb.ins().band_imm_s(p32, !0xFFF);
        let same = self.fb.ins().icmp(IntCC::Equal, tag, ptag);
        let valid = self.fb.ins().icmp_imm_s(IntCC::NotEqual, valid, 0);
        let hit = self.fb.ins().band(same, valid);
        self.fb.ins().brif(hit, fast, &[], slow, &[]);

        // Hit: access the line's bytes (big-endian).
        self.fb.switch_to_block(fast);
        let o15 = self.fb.ins().band_imm_s(off, 15);
        let bp = self.fb.ins().iadd(lp, o15);
        let ty = match size {
            1 => types::I8,
            2 => types::I16,
            4 => types::I32,
            _ => types::I64,
        };
        if let Some(v) = value {
            let v = if size == 8 {
                v
            } else {
                self.fb.ins().ireduce(ty, v)
            };
            let v = if size == 1 { v } else { self.fb.ins().bswap(v) };
            self.fb.ins().store(Self::mf(), v, bp, o.dline_bytes);
            let one = self.fb.ins().iconst(types::I8, 1);
            self.fb.ins().store(Self::mf(), one, lp, o.dline_dirty);
        } else {
            let v = self.fb.ins().load(ty, Self::mf(), bp, o.dline_bytes);
            let v = if size == 1 { v } else { self.fb.ins().bswap(v) };
            let v = match (size, signed) {
                (8, _) => v,
                (_, true) => self.fb.ins().sextend(types::I64, v),
                (_, false) => self.fb.ins().uextend(types::I64, v),
            };
            self.set(t, v);
        }
        self.fb.ins().jump(merge, &[]);

        // Anything else: the interpreter.
        self.fb.switch_to_block(slow);
        self.store_state(before);
        let wv = self.fb.ins().iconst(types::I32, w as i32 as i64);
        let kv = self.fb.ins().iconst(types::I32, k as i64);
        let call = self.fb.ins().call(self.helper, &[self.cpu, wv, kv]);
        let r = self.fb.inst_results(call)[0];
        let c = self
            .fb
            .ins()
            .load(types::I64, Self::mf(), self.cpu, o.cycles);
        self.fb.def_var(self.cyc, c);
        let ret = self.fb.create_block();
        self.fb.ins().brif(r, ret, &[], merge, &[]);
        self.fb.switch_to_block(ret);
        let v = self
            .fb
            .ins()
            .iconst(types::I32, ((k + 1) | STATE_STORED) as i64);
        self.fb.ins().return_(&[v]);

        self.fb.switch_to_block(merge);
    }

    fn sext32(&mut self, v: Value) -> Value {
        let v = self.fb.ins().ireduce(types::I32, v);
        self.fb.ins().sextend(types::I64, v)
    }

    fn bool64(&mut self, c: Value) -> Value {
        self.fb.ins().uextend(types::I64, c)
    }

    /// Set taken/target for a conditional branch at `a`.
    fn cond(&mut self, cond: Value, w: u32, a: u64) {
        let target = a.wrapping_add(4).wrapping_add((simm(w) << 2) as u64);
        let t = self.fb.ins().iconst(types::I64, target as i64);
        self.fb.def_var(self.taken, cond);
        self.fb.def_var(self.target, t);
    }

    fn jump(&mut self, target: Value) {
        let one = self.fb.ins().iconst(types::I8, 1);
        self.fb.def_var(self.taken, one);
        self.fb.def_var(self.target, target);
    }

    /// Emit native instruction `w` at address `a`.
    fn op(&mut self, w: u32, a: u64) {
        let (s, t, d) = (rs(w), rt(w), rd(w));
        match w >> 26 {
            0x00 => self.special(w, a),
            0x01 => {
                let v = self.get(s);
                let cond = if rt(w) & 1 == 0 {
                    self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, v, 0)
                } else {
                    self.fb
                        .ins()
                        .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, v, 0)
                };
                if rt(w) & 0x10 != 0 {
                    self.set_const(31, a.wrapping_add(8));
                }
                self.cond(cond, w, a);
            }
            0x02 | 0x03 => {
                let target = (a.wrapping_add(4) & !0x0FFF_FFFF) | (((w & 0x03FF_FFFF) as u64) << 2);
                if w >> 26 == 0x03 {
                    self.set_const(31, a.wrapping_add(8));
                }
                let t = self.fb.ins().iconst(types::I64, target as i64);
                self.jump(t);
            }
            op @ (0x04..=0x07 | 0x14..=0x17) => {
                let vs = self.get(s);
                let cond = match op & 3 {
                    0 => {
                        let vt = self.get(t);
                        self.fb.ins().icmp(IntCC::Equal, vs, vt)
                    }
                    1 => {
                        let vt = self.get(t);
                        self.fb.ins().icmp(IntCC::NotEqual, vs, vt)
                    }
                    2 => self
                        .fb
                        .ins()
                        .icmp_imm_s(IntCC::SignedLessThanOrEqual, vs, 0),
                    _ => self.fb.ins().icmp_imm_s(IntCC::SignedGreaterThan, vs, 0),
                };
                self.cond(cond, w, a);
            }
            0x09 => {
                let v = self.get(s);
                let r = self.fb.ins().iadd_imm_s(v, simm(w));
                let r = self.sext32(r);
                self.set(t, r);
            }
            0x0A => {
                let v = self.get(s);
                let c = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, v, simm(w));
                let r = self.bool64(c);
                self.set(t, r);
            }
            0x0B => {
                let v = self.get(s);
                let c = self
                    .fb
                    .ins()
                    .icmp_imm_s(IntCC::UnsignedLessThan, v, simm(w));
                let r = self.bool64(c);
                self.set(t, r);
            }
            0x0C => {
                let v = self.get(s);
                let r = self.fb.ins().band_imm_s(v, (w & 0xFFFF) as i64);
                self.set(t, r);
            }
            0x0D => {
                let v = self.get(s);
                let r = self.fb.ins().bor_imm_s(v, (w & 0xFFFF) as i64);
                self.set(t, r);
            }
            0x0E => {
                let v = self.get(s);
                let r = self.fb.ins().bxor_imm_s(v, (w & 0xFFFF) as i64);
                self.set(t, r);
            }
            0x0F => self.set_const(t, ((w & 0xFFFF) << 16) as i32 as i64 as u64),
            0x19 => {
                let v = self.get(s);
                let r = self.fb.ins().iadd_imm_s(v, simm(w));
                self.set(t, r);
            }
            _ => unreachable!("not a native instruction: {w:08X}"),
        }
        let _ = d;
    }

    fn special(&mut self, w: u32, a: u64) {
        let (s, t, d) = (rs(w), rt(w), rd(w));
        let o = self.off;
        match w & 0x3F {
            0x00 | 0x02 => {
                let v = self.get(t);
                let v = self.fb.ins().ireduce(types::I32, v);
                let r = if w & 0x3F == 0 {
                    self.fb.ins().ishl_imm_s(v, sa(w))
                } else {
                    self.fb.ins().ushr_imm_s(v, sa(w))
                };
                let r = self.fb.ins().sextend(types::I64, r);
                self.set(d, r);
            }
            0x03 => {
                let v = self.get(t);
                let r = self.fb.ins().sshr_imm_s(v, sa(w));
                let r = self.sext32(r);
                self.set(d, r);
            }
            0x04 | 0x06 => {
                let v = self.get(t);
                let v = self.fb.ins().ireduce(types::I32, v);
                let sh = self.get(s);
                let sh = self.fb.ins().ireduce(types::I32, sh);
                let sh = self.fb.ins().band_imm_s(sh, 31);
                let r = if w & 0x3F == 0x04 {
                    self.fb.ins().ishl(v, sh)
                } else {
                    self.fb.ins().ushr(v, sh)
                };
                let r = self.fb.ins().sextend(types::I64, r);
                self.set(d, r);
            }
            0x07 => {
                let v = self.get(t);
                let sh = self.get(s);
                let sh = self.fb.ins().band_imm_s(sh, 31);
                let r = self.fb.ins().sshr(v, sh);
                let r = self.sext32(r);
                self.set(d, r);
            }
            0x08 => {
                let target = self.get(s);
                self.jump(target);
            }
            0x09 => {
                let target = self.get(s);
                self.jump(target);
                self.set_const(d, a.wrapping_add(8));
            }
            0x0F => {}
            0x10 | 0x12 => {
                let off = if w & 0x3F == 0x10 { o.hi } else { o.lo };
                let v = self.fb.ins().load(types::I64, Self::mf(), self.cpu, off);
                self.set(d, v);
            }
            0x11 | 0x13 => {
                let off = if w & 0x3F == 0x11 { o.hi } else { o.lo };
                let v = self.get(s);
                self.store64(v, off);
            }
            0x14 | 0x16 | 0x17 => {
                let v = self.get(t);
                let sh = self.get(s);
                let sh = self.fb.ins().band_imm_s(sh, 63);
                let r = match w & 0x3F {
                    0x14 => self.fb.ins().ishl(v, sh),
                    0x16 => self.fb.ins().ushr(v, sh),
                    _ => self.fb.ins().sshr(v, sh),
                };
                self.set(d, r);
            }
            0x21 | 0x23 => {
                let x = self.get(s);
                let y = self.get(t);
                let r = if w & 0x3F == 0x21 {
                    self.fb.ins().iadd(x, y)
                } else {
                    self.fb.ins().isub(x, y)
                };
                let r = self.sext32(r);
                self.set(d, r);
            }
            op @ (0x24..=0x27 | 0x2A | 0x2B | 0x2D | 0x2F) => {
                let x = self.get(s);
                let y = self.get(t);
                let r = match op {
                    0x24 => self.fb.ins().band(x, y),
                    0x25 => self.fb.ins().bor(x, y),
                    0x26 => self.fb.ins().bxor(x, y),
                    0x27 => {
                        let r = self.fb.ins().bor(x, y);
                        self.fb.ins().bnot(r)
                    }
                    0x2A => {
                        let c = self.fb.ins().icmp(IntCC::SignedLessThan, x, y);
                        self.bool64(c)
                    }
                    0x2B => {
                        let c = self.fb.ins().icmp(IntCC::UnsignedLessThan, x, y);
                        self.bool64(c)
                    }
                    0x2D => self.fb.ins().iadd(x, y),
                    _ => self.fb.ins().isub(x, y),
                };
                self.set(d, r);
            }
            op @ (0x38 | 0x3A..=0x3C | 0x3E | 0x3F) => {
                let v = self.get(t);
                let sh = sa(w) + if op >= 0x3C { 32 } else { 0 };
                let r = match op & 3 {
                    0 => self.fb.ins().ishl_imm_s(v, sh),
                    2 => self.fb.ins().ushr_imm_s(v, sh),
                    _ => self.fb.ins().sshr_imm_s(v, sh),
                };
                self.set(d, r);
            }
            _ => unreachable!("not a native instruction: {w:08X}"),
        }
    }
}
