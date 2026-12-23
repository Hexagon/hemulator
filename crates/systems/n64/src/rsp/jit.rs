//! RSP recompiler: native code for blocks of the block engine
//! (`block.rs`), generated with Cranelift.
//!
//! A compiled block is a function `fn(ctx, from) -> exit`: it runs the
//! issues of the block starting at issue `from` and returns the index of
//! the issue it stopped before (`issues.len()` when it ran to the end).
//! Everything the interpreter does between issues is kept:
//!
//! - the time budget (`clock`) is charged per issue with the cost the block
//!   engine computed, and the block stops at the first issue boundary with
//!   no time left;
//! - SP DMA advances after every issue while it is busy; DMA into IMEM or a
//!   halted RSP stops the block at the next boundary.
//!
//! Scalar ALU, branch, jump and DMEM load/store instructions are compiled
//! to native code. COP0, COP2 (vector unit) and LWC2/SWC2 instructions call
//! back into the interpreter's implementation, so their semantics are shared.
//!
//! Branches are only resolved at the end of a block (the block ends with
//! the delay slot): the branch issue stores `taken` and `target` in the
//! context and the block engine sets PC, branch unit and pipeline state from
//! them when the function returns.
//!
//! Compilation runs on a background thread, so the emulation never waits for
//! it: a block runs in the block interpreter until its code arrives, with the
//! same results.
//!
//! Compiled code is cached by block content (start PC, entry pipeline state
//! and the instruction words), so microcode that is swapped in and out of
//! IMEM is compiled once.

use super::block::Block;
use super::{Rsp, RspHost};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, MemFlagsData, Signature, Value};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Switch, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, FuncId, Linkage, Module};
use std::collections::HashMap;
use std::mem::offset_of;
use std::sync::mpsc::{channel, Receiver, Sender};

/// Compiled block entry point.
pub(super) type JitFn = unsafe extern "C" fn(*mut JitCtx, u32) -> u32;

/// State shared between compiled code, the helpers and the block engine.
#[repr(C)]
pub(super) struct JitCtx {
    regs: *mut u32,
    dmem: *mut u8,
    clock: *mut i64,
    busy_read: *const bool,
    busy_write: *const bool,
    /// Branch of the current block taken (set by the branch issue).
    pub(super) taken: u32,
    /// Its target (already masked to 12 bits).
    pub(super) target: u32,
    /// IMEM generation when the block started.
    gen0: u64,
    rsp: *mut Rsp,
    host: *mut (dyn RspHost + 'static),
}

impl Default for JitCtx {
    fn default() -> Self {
        Self {
            regs: std::ptr::null_mut(),
            dmem: std::ptr::null_mut(),
            clock: std::ptr::null_mut(),
            busy_read: std::ptr::null(),
            busy_write: std::ptr::null(),
            taken: 0,
            target: 0,
            gen0: 0,
            rsp: std::ptr::null_mut(),
            host: std::ptr::null_mut::<NullHost>(),
        }
    }
}

struct NullHost;
impl RspHost for NullHost {
    fn rdram_read_u32(&mut self, _: u32) -> u32 {
        0
    }
    fn rdram_write_u32(&mut self, _: u32, _: u32) {}
    fn set_sp_interrupt(&mut self, _: bool) {}
    fn dpc_read(&mut self, _: u32, _: &[u8; 4096]) -> u32 {
        0
    }
    fn dpc_write(&mut self, _: u32, _: u32, _: &[u8; 4096]) {}
}

// ----------------------------------------------------------------------
// Helpers called from compiled code.

/// SAFETY (all helpers): `ctx` is the context `Rsp::exec_native` set up for
/// this call; its `rsp` and `host` pointers are valid and not otherwise
/// borrowed while compiled code runs.
unsafe fn parts<'a>(ctx: *mut JitCtx) -> (&'a mut Rsp, &'a mut dyn RspHost) {
    let c = &mut *ctx;
    (&mut *c.rsp, &mut *c.host)
}

/// Any instruction the recompiler does not compile (COP0, COP2 moves,
/// BREAK). Returns 1 when the RSP halted.
unsafe extern "C" fn helper_generic(ctx: *mut JitCtx, op: u32, pc: u32) -> u32 {
    let (rsp, host) = parts(ctx);
    rsp.pc = pc;
    rsp.execute(op, host);
    rsp.r[0] = 0;
    rsp.status.halted as u32
}

/// COP2 computational instruction.
unsafe extern "C" fn helper_vu(ctx: *mut JitCtx, op: u32) {
    let (rsp, _) = parts(ctx);
    rsp.vu.execute(op);
}

/// LWC2.
unsafe extern "C" fn helper_lwc2(ctx: *mut JitCtx, op: u32, base: u32) {
    let (rsp, _) = parts(ctx);
    rsp.vu.load(op, base, &rsp.dmem);
}

/// SWC2.
unsafe extern "C" fn helper_swc2(ctx: *mut JitCtx, op: u32, base: u32) {
    let (rsp, _) = parts(ctx);
    rsp.vu.store(op, base, &mut rsp.dmem);
}

/// Advance SP DMA by `cost` units. Returns 1 when IMEM changed.
unsafe extern "C" fn helper_dma(ctx: *mut JitCtx, cost: u32) -> u32 {
    let gen0 = (*ctx).gen0;
    let (rsp, host) = parts(ctx);
    rsp.dma_step(cost, host);
    (rsp.imem_gen != gen0) as u32
}

// ----------------------------------------------------------------------

/// Cache key: block content.
#[derive(Clone, PartialEq, Eq, Hash)]
struct CodeKey {
    start_pc: u32,
    entry: [u64; 4],
    words: Vec<u32>,
}

impl CodeKey {
    fn of(b: &Block) -> Self {
        Self {
            start_pc: b.start_pc,
            entry: b.key.0,
            words: b.words.clone(),
        }
    }
}

/// Result from the compiler thread.
struct Compiled {
    key: CodeKey,
    f: Option<JitFn>,
}

/// Recompiler client, owned by the RSP.
pub(super) struct Jit {
    tx: Sender<Box<Block>>,
    rx: Receiver<Compiled>,
    /// Requests not answered yet.
    pending: usize,
    /// Compiled code by content (outer `None`: requested).
    cache: HashMap<CodeKey, Option<Option<JitFn>>>,
}

impl Jit {
    /// Start the recompiler, or `None` when the host is not supported.
    pub(super) fn new() -> Option<Self> {
        // Check the host before starting a thread for it.
        Compiler::new()?;
        let (tx, requests) = channel();
        let (done, rx) = channel();
        std::thread::Builder::new()
            .name("rsp-jit".into())
            .spawn(move || compiler_thread(requests, done))
            .ok()?;
        Some(Self {
            tx,
            rx,
            pending: 0,
            cache: HashMap::new(),
        })
    }

    /// Collect finished code. Returns true when there was any.
    #[inline]
    pub(super) fn collect(&mut self) -> bool {
        self.pending != 0 && self.collect_pending()
    }

    fn collect_pending(&mut self) -> bool {
        let before = self.pending;
        while let Ok(c) = self.rx.try_recv() {
            self.pending -= 1;
            self.cache.insert(c.key, Some(c.f));
        }
        self.pending != before
    }

    /// Native code for `b`: `Some(None)` when it cannot be compiled, `None`
    /// while it is being compiled (which the first call asks for).
    pub(super) fn get(&mut self, b: &Block) -> Option<Option<JitFn>> {
        let key = CodeKey::of(b);
        if let Some(f) = self.cache.get(&key) {
            return *f;
        }
        if self.tx.send(Box::new(b.clone())).is_err() {
            return Some(None);
        }
        self.pending += 1;
        // Tests run native code from the first chance on.
        if cfg!(test) {
            let c = self.rx.recv().ok()?;
            self.pending -= 1;
            self.cache.insert(c.key, Some(c.f));
            return Some(c.f);
        }
        self.cache.insert(key, None);
        None
    }
}

/// Compiles requests until the client goes away.
fn compiler_thread(rx: Receiver<Box<Block>>, tx: Sender<Compiled>) {
    let Some(mut c) = Compiler::new() else {
        return;
    };
    while let Ok(b) = rx.recv() {
        let f = c.compile(&b);
        let key = CodeKey::of(&b);
        if tx.send(Compiled { key, f }).is_err() {
            return;
        }
    }
}

/// Cranelift module and codegen state (compiler thread only).
struct Compiler {
    module: Option<JITModule>,
    fctx: FunctionBuilderContext,
    helpers: [FuncId; 5],
}

impl Drop for Compiler {
    fn drop(&mut self) {
        if let Some(m) = self.module.take() {
            // SAFETY: the owning `Rsp` is being dropped or gone; no compiled
            // function can be called any more.
            unsafe { m.free_memory() };
        }
    }
}

impl Compiler {
    /// Create the recompiler for the host, or `None` when the host is not
    /// supported.
    fn new() -> Option<Self> {
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").ok()?;
        flags.set("use_colocated_libcalls", "false").ok()?;
        flags.set("is_pic", "false").ok()?;
        flags.set("enable_verifier", "false").ok()?;
        let isa = cranelift_native::builder()
            .ok()?
            .finish(settings::Flags::new(flags))
            .ok()?;
        let mut jb = JITBuilder::with_isa(isa, default_libcall_names());
        jb.symbol("rsp_generic", helper_generic as *const u8);
        jb.symbol("rsp_vu", helper_vu as *const u8);
        jb.symbol("rsp_lwc2", helper_lwc2 as *const u8);
        jb.symbol("rsp_swc2", helper_swc2 as *const u8);
        jb.symbol("rsp_dma", helper_dma as *const u8);
        let mut module = JITModule::new(jb);
        let ptr = module.target_config().pointer_type();
        let cc = module.isa().default_call_conv();
        let sig = |params: &[types::Type], ret: Option<types::Type>| {
            let mut s = Signature::new(cc);
            s.params.push(AbiParam::new(ptr));
            for &p in params {
                s.params.push(AbiParam::new(p));
            }
            if let Some(r) = ret {
                s.returns.push(AbiParam::new(r));
            }
            s
        };
        let i32t = types::I32;
        let mut decl =
            |name: &str, s: Signature| module.declare_function(name, Linkage::Import, &s).ok();
        let helpers = [
            decl("rsp_generic", sig(&[i32t, i32t], Some(i32t)))?,
            decl("rsp_vu", sig(&[i32t], None))?,
            decl("rsp_lwc2", sig(&[i32t, i32t], None))?,
            decl("rsp_swc2", sig(&[i32t, i32t], None))?,
            decl("rsp_dma", sig(&[i32t], Some(i32t)))?,
        ];
        Some(Self {
            module: Some(module),
            fctx: FunctionBuilderContext::new(),
            helpers,
        })
    }

    fn compile(&mut self, b: &Block) -> Option<JitFn> {
        let module = self.module.as_mut()?;
        let ptr = module.target_config().pointer_type();
        let cc: CallConv = module.isa().default_call_conv();
        let mut sig = Signature::new(cc);
        sig.params.push(AbiParam::new(ptr));
        sig.params.push(AbiParam::new(types::I32));
        sig.returns.push(AbiParam::new(types::I32));
        let id = module.declare_anonymous_function(&sig).ok()?;
        let fcfg = module.target_config();
        let mut ctx = module.make_context();
        ctx.func.signature = sig;
        {
            let fb = FunctionBuilder::new(&mut ctx.func, &mut self.fctx);
            let mut hrefs = Vec::new();
            for h in self.helpers {
                hrefs.push(module.declare_func_in_func(h, fb.func));
            }
            let mut g = Gen {
                fb,
                ptr,
                ctx: Value::from_u32(0),
                regs: Value::from_u32(0),
                dmem: Value::from_u32(0),
                stop: Variable::from_u32(0),
                helpers: hrefs,
            };
            g.build(b);
            g.fb.finalize(fcfg);
        }
        module.define_function(id, &mut ctx).ok()?;
        module.clear_context(&mut ctx);
        module.finalize_definitions().ok()?;
        let p = module.get_finalized_function(id);
        // SAFETY: `p` is the finalized function with signature `JitFn`.
        Some(unsafe { std::mem::transmute::<*const u8, JitFn>(p) })
    }
}

/// Whether the recompiler can handle block `b`.
pub(super) fn supported(b: &Block) -> bool {
    // Entering in a delay slot, or a branch in a delay slot, is left to the
    // interpreter path (rare).
    if b.entry_in_delay {
        return false;
    }
    if b.delay_end.is_some() {
        let last = b.issues.last().unwrap();
        let ops = if last.dual {
            [last.op0, last.op1].to_vec()
        } else {
            vec![last.op0]
        };
        if ops.iter().any(|&op| is_branch(op)) {
            return false;
        }
    }
    true
}

fn is_branch(op: u32) -> bool {
    match op >> 26 {
        0x00 => matches!(op & 0x3F, 0x08 | 0x09),
        0x01 => matches!(op >> 16 & 31, 0x00 | 0x01 | 0x10 | 0x11),
        0x02..=0x07 => true,
        _ => false,
    }
}

struct Gen<'a> {
    fb: FunctionBuilder<'a>,
    ptr: types::Type,
    ctx: Value,
    regs: Value,
    dmem: Value,
    stop: Variable,
    helpers: Vec<cranelift_codegen::ir::FuncRef>,
}

const H_GENERIC: usize = 0;
const H_VU: usize = 1;
const H_LWC2: usize = 2;
const H_SWC2: usize = 3;
const H_DMA: usize = 4;

impl Gen<'_> {
    fn mf() -> MemFlagsData {
        MemFlagsData::trusted()
    }

    fn build(&mut self, b: &Block) {
        let n = b.issues.len();
        let entry = self.fb.create_block();
        self.fb.append_block_params_for_function_params(entry);
        self.fb.switch_to_block(entry);
        self.ctx = self.fb.block_params(entry)[0];
        let from = self.fb.block_params(entry)[1];
        self.stop = self.fb.declare_var(types::I32);
        let zero = self.fb.ins().iconst(types::I32, 0);
        self.fb.def_var(self.stop, zero);
        self.regs = self.load_ptr(offset_of!(JitCtx, regs));
        self.dmem = self.load_ptr(offset_of!(JitCtx, dmem));

        let run: Vec<_> = (0..n).map(|_| self.fb.create_block()).collect();
        let chk: Vec<_> = (0..n).map(|_| self.fb.create_block()).collect();
        let done = self.fb.create_block();

        let mut sw = Switch::new();
        for (k, blk) in run.iter().enumerate() {
            sw.set_entry(k as u128, *blk);
        }
        sw.emit(&mut self.fb, from, run[0]);

        for (k, iss) in b.issues.iter().enumerate() {
            // Boundary check before issue k (not when entering at k).
            if k > 0 {
                self.fb.switch_to_block(chk[k]);
                let clock_p = self.load_ptr(offset_of!(JitCtx, clock));
                let clk = self.fb.ins().load(types::I64, Self::mf(), clock_p, 0);
                let out = self
                    .fb
                    .ins()
                    .icmp_imm_s(IntCC::SignedLessThanOrEqual, clk, 0);
                let stop = self.fb.use_var(self.stop);
                let stopped = self.fb.ins().icmp_imm_s(IntCC::NotEqual, stop, 0);
                let cond = self.fb.ins().bor(out, stopped);
                let ret = self.fb.create_block();
                self.fb.ins().brif(cond, ret, &[], run[k], &[]);
                self.fb.switch_to_block(ret);
                let kv = self.fb.ins().iconst(types::I32, k as i64);
                self.fb.ins().return_(&[kv]);
            }

            self.fb.switch_to_block(run[k]);
            let pc = b.pcs[k];
            self.op(iss.op0, pc);
            if iss.dual {
                self.op(iss.op1, (pc + 4) & 0xFFC);
            }
            // Charge the issue.
            let mut cost = self.fb.ins().iconst(types::I32, iss.cost as i64);
            if k == n - 1 {
                if let Some(d) = &b.delay_end {
                    let taken = self.fb.ins().load(
                        types::I32,
                        Self::mf(),
                        self.ctx,
                        offset_of!(JitCtx, taken) as i32,
                    );
                    let extra = self.fb.ins().iconst(types::I32, d.taken_extra as i64);
                    let z = self.fb.ins().iconst(types::I32, 0);
                    let add = self.fb.ins().select(taken, extra, z);
                    cost = self.fb.ins().iadd(cost, add);
                }
            }
            let clock_p = self.load_ptr(offset_of!(JitCtx, clock));
            let clk = self.fb.ins().load(types::I64, Self::mf(), clock_p, 0);
            let cost64 = self.fb.ins().uextend(types::I64, cost);
            let clk = self.fb.ins().isub(clk, cost64);
            self.fb.ins().store(Self::mf(), clk, clock_p, 0);
            let br_p = self.load_ptr(offset_of!(JitCtx, busy_read));
            let bw_p = self.load_ptr(offset_of!(JitCtx, busy_write));
            let br = self.fb.ins().load(types::I8, Self::mf(), br_p, 0);
            let bw = self.fb.ins().load(types::I8, Self::mf(), bw_p, 0);
            let busy = self.fb.ins().bor(br, bw);
            let dma = self.fb.create_block();
            let next = if k + 1 < n { chk[k + 1] } else { done };
            self.fb.ins().brif(busy, dma, &[], next, &[]);
            self.fb.switch_to_block(dma);
            let call = self.fb.ins().call(self.helpers[H_DMA], &[self.ctx, cost]);
            let r = self.fb.inst_results(call)[0];
            let s = self.fb.use_var(self.stop);
            let s = self.fb.ins().bor(s, r);
            self.fb.def_var(self.stop, s);
            self.fb.ins().jump(next, &[]);
        }
        self.fb.switch_to_block(done);
        let nv = self.fb.ins().iconst(types::I32, n as i64);
        self.fb.ins().return_(&[nv]);
        self.fb.seal_all_blocks();
    }

    fn load_ptr(&mut self, off: usize) -> Value {
        self.fb
            .ins()
            .load(self.ptr, Self::mf(), self.ctx, off as i32)
    }

    fn get(&mut self, r: usize) -> Value {
        if r == 0 {
            return self.fb.ins().iconst(types::I32, 0);
        }
        self.fb
            .ins()
            .load(types::I32, Self::mf(), self.regs, (4 * r) as i32)
    }

    fn set(&mut self, r: usize, v: Value) {
        if r != 0 {
            self.fb
                .ins()
                .store(Self::mf(), v, self.regs, (4 * r) as i32);
        }
    }

    fn imm32(&mut self, v: u32) -> Value {
        self.fb.ins().iconst(types::I32, v as i32 as i64)
    }

    /// DMEM byte address `(a + off) & 0xFFF` as a host pointer.
    fn dmem_addr(&mut self, a: Value, off: u32) -> Value {
        let a = if off != 0 {
            self.fb.ins().iadd_imm_s(a, off as i64)
        } else {
            a
        };
        let a = self.fb.ins().band_imm_s(a, 0xFFF);
        let a = self.fb.ins().uextend(self.ptr, a);
        self.fb.ins().iadd(self.dmem, a)
    }

    fn load_byte(&mut self, a: Value, off: u32) -> Value {
        let p = self.dmem_addr(a, off);
        self.fb.ins().uload8(types::I32, Self::mf(), p, 0)
    }

    fn store_byte(&mut self, a: Value, off: u32, v: Value) {
        let p = self.dmem_addr(a, off);
        self.fb.ins().istore8(Self::mf(), v, p, 0);
    }

    fn load_half(&mut self, a: Value) -> Value {
        let hi = self.load_byte(a, 0);
        let lo = self.load_byte(a, 1);
        let hi = self.fb.ins().ishl_imm_s(hi, 8);
        self.fb.ins().bor(hi, lo)
    }

    fn set_branch(&mut self, taken: Value, target: Value) {
        let t = self.fb.ins().band_imm_s(target, 0xFFF);
        self.fb.ins().store(
            Self::mf(),
            taken,
            self.ctx,
            offset_of!(JitCtx, taken) as i32,
        );
        self.fb
            .ins()
            .store(Self::mf(), t, self.ctx, offset_of!(JitCtx, target) as i32);
    }

    fn bool32(&mut self, cc: IntCC, a: Value, b: Value) -> Value {
        let c = self.fb.ins().icmp(cc, a, b);
        self.fb.ins().uextend(types::I32, c)
    }

    fn bool32_imm(&mut self, cc: IntCC, a: Value, imm: i64) -> Value {
        let c = self.fb.ins().icmp_imm_s(cc, a, imm);
        self.fb.ins().uextend(types::I32, c)
    }

    fn call_generic(&mut self, op: u32, pc: u32) {
        let opv = self.imm32(op);
        let pcv = self.imm32(pc);
        let call = self
            .fb
            .ins()
            .call(self.helpers[H_GENERIC], &[self.ctx, opv, pcv]);
        let r = self.fb.inst_results(call)[0];
        let s = self.fb.use_var(self.stop);
        let s = self.fb.ins().bor(s, r);
        self.fb.def_var(self.stop, s);
    }

    /// Emit one instruction at `pc` (mirrors `Rsp::execute`).
    fn op(&mut self, op: u32, pc: u32) {
        let rs = (op >> 21 & 31) as usize;
        let rt = (op >> 16 & 31) as usize;
        let rd = (op >> 11 & 31) as usize;
        let sa = (op >> 6 & 31) as i64;
        let imm = op as u16 as i16 as i32 as u32;
        let target = pc.wrapping_add(4).wrapping_add(imm << 2);
        let link = (pc + 8) & 0xFFF;
        match op >> 26 {
            0x00 => {
                let s = self.get(rs);
                let t = self.get(rt);
                let v = match op & 0x3F {
                    0x00 => self.fb.ins().ishl_imm_s(t, sa),
                    0x02 => self.fb.ins().ushr_imm_s(t, sa),
                    0x03 => self.fb.ins().sshr_imm_s(t, sa),
                    0x04 => self.fb.ins().ishl(t, s),
                    0x06 => self.fb.ins().ushr(t, s),
                    0x07 => self.fb.ins().sshr(t, s),
                    0x08 => {
                        let one = self.imm32(1);
                        self.set_branch(one, s);
                        return;
                    }
                    0x09 => {
                        let one = self.imm32(1);
                        self.set_branch(one, s);
                        let l = self.imm32(link);
                        self.set(rd, l);
                        return;
                    }
                    0x0D => {
                        self.call_generic(op, pc);
                        return;
                    }
                    0x20 | 0x21 => self.fb.ins().iadd(s, t),
                    0x22 | 0x23 => self.fb.ins().isub(s, t),
                    0x24 => self.fb.ins().band(s, t),
                    0x25 => self.fb.ins().bor(s, t),
                    0x26 => self.fb.ins().bxor(s, t),
                    0x27 => {
                        let o = self.fb.ins().bor(s, t);
                        self.fb.ins().bnot(o)
                    }
                    0x2A => self.bool32(IntCC::SignedLessThan, s, t),
                    0x2B => self.bool32(IntCC::UnsignedLessThan, s, t),
                    // Invalid SPECIAL opcodes behave like SRLV rd, rs, rs.
                    _ => self.fb.ins().ushr(s, s),
                };
                self.set(rd, v);
            }
            0x01 => {
                let s = self.get(rs);
                let cond = match rt {
                    0x00 | 0x10 => self.bool32_imm(IntCC::SignedLessThan, s, 0),
                    0x01 | 0x11 => self.bool32_imm(IntCC::SignedGreaterThanOrEqual, s, 0),
                    _ => return,
                };
                let tv = self.imm32(target);
                self.set_branch(cond, tv);
                if rt & 0x10 != 0 {
                    let l = self.imm32(link);
                    self.set(31, l);
                }
            }
            0x02 | 0x03 => {
                let one = self.imm32(1);
                let tv = self.imm32((op & 0x03FF_FFFF) << 2);
                if op >> 26 == 0x03 {
                    let l = self.imm32(link);
                    self.set(31, l);
                }
                self.set_branch(one, tv);
            }
            0x04..=0x07 => {
                let s = self.get(rs);
                let cond = match op >> 26 {
                    0x04 => {
                        let t = self.get(rt);
                        self.bool32(IntCC::Equal, s, t)
                    }
                    0x05 => {
                        let t = self.get(rt);
                        self.bool32(IntCC::NotEqual, s, t)
                    }
                    0x06 => self.bool32_imm(IntCC::SignedLessThanOrEqual, s, 0),
                    _ => self.bool32_imm(IntCC::SignedGreaterThan, s, 0),
                };
                let tv = self.imm32(target);
                self.set_branch(cond, tv);
            }
            0x08..=0x0F => {
                let s = self.get(rs);
                let v = match op >> 26 {
                    0x08 | 0x09 => self.fb.ins().iadd_imm_s(s, imm as i32 as i64),
                    0x0A => self.bool32_imm(IntCC::SignedLessThan, s, imm as i32 as i64),
                    0x0B => {
                        let iv = self.imm32(imm);
                        self.bool32(IntCC::UnsignedLessThan, s, iv)
                    }
                    0x0C => self.fb.ins().band_imm_s(s, (op & 0xFFFF) as i64),
                    0x0D => self.fb.ins().bor_imm_s(s, (op & 0xFFFF) as i64),
                    0x0E => self.fb.ins().bxor_imm_s(s, (op & 0xFFFF) as i64),
                    _ => self.imm32((op & 0xFFFF) << 16),
                };
                self.set(rt, v);
            }
            0x10 => self.call_generic(op, pc),
            0x12 => {
                if (0x10..=0x1F).contains(&rs) {
                    let opv = self.imm32(op);
                    self.fb.ins().call(self.helpers[H_VU], &[self.ctx, opv]);
                } else {
                    self.call_generic(op, pc);
                }
            }
            0x20 | 0x21 | 0x23 | 0x24 | 0x25 | 0x27 => {
                if rt == 0 {
                    return;
                }
                let s = self.get(rs);
                let a = self.fb.ins().iadd_imm_s(s, imm as i32 as i64);
                let v = match op >> 26 {
                    0x20 => {
                        let b = self.load_byte(a, 0);
                        let b = self.fb.ins().ireduce(types::I8, b);
                        self.fb.ins().sextend(types::I32, b)
                    }
                    0x24 => self.load_byte(a, 0),
                    0x21 => {
                        let h = self.load_half(a);
                        let h = self.fb.ins().ireduce(types::I16, h);
                        self.fb.ins().sextend(types::I32, h)
                    }
                    0x25 => self.load_half(a),
                    _ => {
                        let hi = self.load_half(a);
                        let a2 = self.fb.ins().iadd_imm_s(a, 2);
                        let lo = self.load_half(a2);
                        let hi = self.fb.ins().ishl_imm_s(hi, 16);
                        self.fb.ins().bor(hi, lo)
                    }
                };
                self.set(rt, v);
            }
            0x28 | 0x29 | 0x2B => {
                let s = self.get(rs);
                let t = self.get(rt);
                let a = self.fb.ins().iadd_imm_s(s, imm as i32 as i64);
                let bytes: u32 = match op >> 26 {
                    0x28 => 1,
                    0x29 => 2,
                    _ => 4,
                };
                for i in 0..bytes {
                    let shift = 8 * (bytes - 1 - i) as i64;
                    let v = if shift != 0 {
                        self.fb.ins().ushr_imm_s(t, shift)
                    } else {
                        t
                    };
                    self.store_byte(a, i, v);
                }
            }
            0x32 | 0x3A => {
                let s = self.get(rs);
                let opv = self.imm32(op);
                let h = if op >> 26 == 0x32 { H_LWC2 } else { H_SWC2 };
                self.fb.ins().call(self.helpers[h], &[self.ctx, opv, s]);
            }
            _ => {} // invalid opcodes are ignored
        }
    }
}

impl Rsp {
    /// Run compiled block `b` (native code `f`) from issue `from`. Returns
    /// the issue it stopped before, or `None` when it ran to the end, and
    /// leaves PC, branch unit and pipeline as the interpreter would.
    pub(super) fn exec_native(
        &mut self,
        b: &Block,
        f: JitFn,
        from: usize,
        host: &mut dyn RspHost,
    ) -> Option<usize> {
        // SAFETY: the lifetime of `host` is erased for the duration of the
        // call only; compiled code and helpers never keep it.
        let host: *mut (dyn RspHost + '_) = host;
        let host: *mut (dyn RspHost + 'static) = unsafe { std::mem::transmute(host) };
        let me: *mut Rsp = self;
        let mut ctx = std::mem::take(&mut self.jit_ctx);
        ctx.regs = self.r.as_mut_ptr();
        ctx.dmem = self.dmem.as_mut_ptr();
        ctx.clock = &mut self.clock;
        ctx.busy_read = &self.dma.busy_read;
        ctx.busy_write = &self.dma.busy_write;
        ctx.gen0 = self.imem_gen;
        ctx.rsp = me;
        ctx.host = host;
        // SAFETY: all pointers in `ctx` point into `self` (or `host`) and
        // stay valid during the call; `self` is not used otherwise until it
        // returns.
        let k = unsafe { f(&mut ctx, from as u32) } as usize;
        ctx.host = std::ptr::null_mut::<NullHost>();
        ctx.rsp = std::ptr::null_mut();
        let (taken, target) = (ctx.taken != 0, ctx.target);
        self.jit_ctx = ctx;

        let n = b.issues.len();
        if k < n {
            let pc = b.pcs[k];
            self.pipeline = b.before[k];
            self.pc = pc;
            self.branch.set_pc(pc);
            if b.delay_end.is_some() && k == n - 1 && taken {
                // Stopped between the branch and its delay slot.
                self.branch.next_pc = target;
                self.branch.state = super::DELAY_SLOT | 1;
                self.branch.nstate = super::DELAY_SLOT | 1;
            }
            return Some(k);
        }
        let last = &b.issues[n - 1];
        let fall = (b.pcs[n - 1] + if last.dual { 8 } else { 4 }) & 0xFFC;
        match &b.delay_end {
            Some(d) => {
                let pc = if taken { target } else { fall };
                let v = if !taken {
                    0
                } else if pc & 4 != 0 {
                    2
                } else {
                    1
                };
                self.pipeline = d.end[v];
                self.pc = pc;
                self.branch.set_pc(pc);
            }
            None => {
                self.pipeline = b.end;
                self.pc = fall;
                self.branch.set_pc(fall);
            }
        }
        None
    }
}
