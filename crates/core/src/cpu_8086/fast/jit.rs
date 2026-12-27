//! Native code for the blocks of [`Cpu8086::run`], generated with Cranelift
//!
//! A block that has run often is compiled to one function that does what
//! the loop over its operations does: the same operations in the same
//! order, on the same state ([`Fast`]), with the same result for the run
//! loop. The common operations on registers and the jumps are native
//! instructions, and so are reads and writes of RAM that the page cache
//! has; every other operation is a call of its handler. Blocks
//! begin and end where they did, and cost the same clock cycles, so a
//! machine runs the same with native code as without.
//!
//! Code is compiled on a background thread. Until it arrives the handlers
//! run the block, so nothing depends on when that is.

use super::ops::{ADC, ADD, AND, CMP, DEC, INC, NEG, NOT, OR, SBB, SUB, TEST};
use super::*;
use crate::codegen::{CodeSpace, Compiler};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::types::{I32, I64, I8};
use cranelift_codegen::ir::{AbiParam, InstBuilder, MemFlagsData, SigRef, Signature, Value};
use cranelift_frontend::FunctionBuilder;
use cranelift_module::FuncId;
use std::mem::offset_of;

/// How often a block runs before it is compiled. The unit tests compile at
/// once, and wait for the code, so that they test it.
pub(super) const HOT: u16 = if cfg!(test) { 1 } else { 50 };

/// The compiler rounds the code of the requests it finds together up to a
/// page of memory. So that every block does not get a page of its own,
/// which makes the host slow at finding the code, requests are sent this
/// many at a time, or after `PATIENCE` runs.
const GROUP: usize = 32;
const PATIENCE: u32 = 256;

#[cfg(test)]
thread_local! {
    /// Which blocks the tests of this thread compile: every one in so many
    pub(super) static EVERY: std::cell::Cell<u32> = const { std::cell::Cell::new(4) };
}

/// Memory for code. When it is nearly full, all code is thrown away.
const CODE_SPACE: usize = if cfg!(test) { 4 << 20 } else { 64 << 20 };

/// `(cpu, rounds) -> flow | index of the operation that gave it << 8 |
/// rounds left << 32`
///
/// A block that jumps to itself, and calls no handler, goes around in its
/// code: at most `rounds` times in all, which is not 0. The rounds left
/// count the one that ended. Other blocks run once and give `rounds` back.
pub(super) type Native = unsafe extern "C" fn(*mut u8, u64) -> u64;

/// What native code does for an operation. The numbers are those of the
/// handlers' parameters: operand size in bytes, operation, condition code.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    /// Its handler is called
    Call,
    MovRegReg(u32),
    MovRegImm(u32),
    AluRegReg(u32, u32),
    AluRegImm(u32, u32),
    UnaryReg(u32, u32),
    Lea(u32),
    Jcc(u32),
    Jmp,
    GoOn,
    CmpRegRegJcc(u32, u32),
    CmpRegImmJcc(u32, u32),
    /// MOVZX or MOVSX (signed, bytes from, bytes to)
    ExtendReg(bool, u32, u32),
    // With an operand in memory. Native code reads and writes RAM that the
    // page cache knows, and calls the handler for everything else.
    MovRegMem(u32),
    MovMemReg(u32),
    MovMemImm(u32),
    ExtendMem(bool, u32, u32),
    AluRegMem(u32, u32),
    /// CMP and TEST only
    AluMemReg(u32, u32),
    AluMemImm(u32, u32),
    PushReg(u32),
    PushImm(u32),
    PopReg(u32),
}

/// An operation of a block, for the compiler
struct Item {
    kind: Kind,
    op: Op,
    /// Where the block keeps `op`, and its handler
    at: usize,
    handler: usize,
}

pub(super) struct Request {
    block: u32,
    generation: u32,
    items: Vec<Item>,
}

pub(super) struct Reply {
    block: u32,
    generation: u32,
    /// The code goes around by itself
    loops: bool,
}

/// Where native code finds things in a `Cpu8086<M>`
#[derive(Clone, Copy)]
struct Layout {
    r: i32,
    zero: i32,
    sign: i32,
    carry: i32,
    link: i32,
    code_end: i32,
    ip: i32,
    seg: i32,
    readable: i32,
    writable: i32,
    stack_mask: i32,
    user: i32,
    code_changed: i32,
    /// The pointer to the page cache
    pages: i32,
    ram: i32,
    ram_len: i32,
    /// [`call_handler`] for this `M`
    call: usize,
}

pub(super) struct Jit {
    compiler: Compiler<Request, Reply>,
    /// Handlers that native code replaces, by their address
    kinds: HashMap<usize, Kind>,
    /// Requests so far
    #[cfg(test)]
    asked: u32,
    /// Requests that wait for company, and the runs since the first one
    waiting: Vec<Request>,
    runs: u32,
}

/// Call the handler of an operation from native code.
///
/// # Safety
///
/// `cpu` is the `Cpu8086<M>` that runs the block, `op` an operation of that
/// block and `handler` its handler.
unsafe extern "C" fn call_handler<M: Memory8086>(
    cpu: *mut u8,
    op: *const Op,
    handler: usize,
) -> u64 {
    // SAFETY: the caller gives a handler of this type, and the CPU and the
    // operation it belongs to.
    unsafe {
        let handler = std::mem::transmute::<usize, Handler<M>>(handler);
        handler(&mut *cpu.cast::<Cpu8086<M>>(), &*op) as u64
    }
}

/// False when the environment variable `HEMU_X86_JIT` is 0
pub(super) fn enabled() -> bool {
    !std::env::var_os("HEMU_X86_JIT").is_some_and(|v| v == "0")
}

impl Jit {
    /// `None` on a host without Cranelift, or when the environment variable
    /// `HEMU_X86_JIT` is 0
    pub(super) fn start<M: Memory8086>(kinds: HashMap<usize, Kind>) -> Option<Box<Self>> {
        if !enabled() {
            return None;
        }
        let fast = offset_of!(Cpu8086<M>, fast);
        let at = |field: usize| (fast + field) as i32;
        let layout = Layout {
            r: at(offset_of!(Fast<M>, r)),
            zero: at(offset_of!(Fast<M>, zero)),
            sign: at(offset_of!(Fast<M>, sign)),
            carry: at(offset_of!(Fast<M>, carry)),
            link: at(offset_of!(Fast<M>, link)),
            code_end: at(offset_of!(Fast<M>, code_end)),
            ip: offset_of!(Cpu8086<M>, ip) as i32,
            seg: at(offset_of!(Fast<M>, seg)),
            readable: at(offset_of!(Fast<M>, readable)),
            writable: at(offset_of!(Fast<M>, writable)),
            stack_mask: at(offset_of!(Fast<M>, stack_mask)),
            user: at(offset_of!(Fast<M>, user)),
            code_changed: at(offset_of!(Fast<M>, code_changed)),
            pages: at(offset_of!(Fast<M>, pages) + offset_of!(Pages, pages)),
            ram: at(offset_of!(Fast<M>, ram)),
            ram_len: at(offset_of!(Fast<M>, ram_len)),
            call: call_handler::<M> as *const () as usize,
        };
        let compiler = Compiler::start("x86-jit", CODE_SPACE, move |space, request| {
            compile(space, layout, request)
        })?;
        Some(Box::new(Self {
            compiler,
            kinds,
            #[cfg(test)]
            asked: 0,
            waiting: Vec::new(),
            runs: 0,
        }))
    }

    /// Ask for the code of a block
    pub(super) fn request<M: Memory8086>(&mut self, n: u32, block: &Block<M>) {
        // Waiting for the code of every block makes the tests slow, and
        // they should mix blocks with and without code anyway
        #[cfg(test)]
        {
            self.asked = self.asked.wrapping_add(1);
            if !self.asked.is_multiple_of(EVERY.get()) {
                return;
            }
        }
        let items: Vec<Item> = block
            .ops
            .iter()
            .map(|(handler, op)| {
                let handler = *handler as usize;
                Item {
                    kind: self.kinds.get(&handler).copied().unwrap_or(Kind::Call),
                    op: *op,
                    at: std::ptr::from_ref(op) as usize,
                    handler,
                }
            })
            .collect();
        // A call of a handler from native code costs more than from the
        // loop over the handlers. Measured, a block is faster as native
        // code when at most a third of its operations are calls.
        let calls = items.iter().filter(|item| item.kind == Kind::Call).count();
        if calls * 3 > items.len() && !cfg!(test) {
            return;
        }
        self.waiting.push(Request {
            block: n,
            generation: block.generation,
            items,
        });
        if self.waiting.len() >= GROUP || cfg!(test) {
            self.send();
        }
    }

    /// Send the requests that wait to the compiler
    fn send(&mut self) {
        self.runs = 0;
        for request in self.waiting.drain(..) {
            self.compiler.request(request);
        }
    }

    /// Give the blocks the code that is ready; `wait`: of every request
    pub(super) fn collect<M: Memory8086>(&mut self, blocks: &Blocks<M>, wait: bool) {
        if !self.waiting.is_empty() {
            self.runs += 1;
            if self.runs >= PATIENCE {
                self.send();
            }
        }
        if !self.compiler.has_result(wait) {
            return;
        }
        while let Some((reply, code)) = self.compiler.result(wait) {
            let (Some(block), Some(code)) = (blocks.blocks.get(reply.block as usize), code) else {
                continue;
            };
            if block.generation == reply.generation && block.key != u64::MAX {
                block.native.set(code);
                block.loops.set(reply.loops);
            }
        }
    }

    /// Whether the memory for code is used up
    pub(super) fn is_full(&self) -> bool {
        self.compiler.is_full()
    }

    /// Throw all code away. No block may keep any of it.
    pub(super) fn reset(&mut self) {
        self.waiting.clear();
        self.compiler.reset();
    }
}

fn compile(
    space: &mut CodeSpace,
    layout: Layout,
    request: Request,
) -> (Reply, Option<(FuncId, usize)>) {
    // A block of native instructions changes nothing that the run loop
    // looks at between two blocks, but for the mark of changed code, so a
    // jump to its own start can stay in the code. A jump to the start has
    // distance 0.
    let pure = request.items.iter().all(|item| item.kind != Kind::Call);
    let loops = pure
        && request.items.last().is_some_and(|item| {
            item.op.imm == 0
                && matches!(
                    item.kind,
                    Kind::Jcc(_)
                        | Kind::Jmp
                        | Kind::GoOn
                        | Kind::CmpRegRegJcc(..)
                        | Kind::CmpRegImmJcc(..)
                )
        });
    let reply = Reply {
        block: request.block,
        generation: request.generation,
        loops,
    };
    let Some(host) = space.convention() else {
        return (reply, None);
    };
    let mut signature = Signature::new(host);
    signature.params = vec![AbiParam::new(I64); 2];
    signature.returns.push(AbiParam::new(I64));
    let code = space.define(signature, |mut fb, config| {
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        let (cpu, mut rounds) = (fb.block_params(entry)[0], fb.block_params(entry)[1]);
        let mut head = None;
        if loops {
            let block = fb.create_block();
            fb.append_block_param(block, I64);
            fb.ins().jump(block, &[rounds.into()]);
            fb.switch_to_block(block);
            rounds = fb.block_params(block)[0];
            head = Some(block);
        }
        let mut call = Signature::new(host);
        call.params = vec![AbiParam::new(I64); 3];
        call.returns.push(AbiParam::new(I64));
        let call = fb.import_signature(call);
        let mut translator = Translator {
            fb,
            cpu,
            layout,
            call,
            rounds,
            head,
        };
        translator.block(&request.items);
        translator.fb.seal_all_blocks();
        translator.fb.finalize(config);
    });
    (reply, code)
}

fn flags() -> MemFlagsData {
    MemFlagsData::trusted()
}

const fn width_mask(w: u32) -> u32 {
    match w {
        1 => 0xFF,
        2 => 0xFFFF,
        _ => u32::MAX,
    }
}

struct Translator<'a> {
    fb: FunctionBuilder<'a>,
    cpu: Value,
    layout: Layout,
    call: SigRef,
    /// The rounds left, with this one
    rounds: Value,
    /// Where a block that goes around starts again
    head: Option<cranelift_codegen::ir::Block>,
}

impl Translator<'_> {
    fn block(&mut self, items: &[Item]) {
        for (i, item) in items.iter().enumerate() {
            let op = &item.op;
            match item.kind {
                Kind::Call => {
                    let flow = self.call(item);
                    let last = i + 1 == items.len();
                    self.after_call(flow, i, last);
                    if last {
                        return;
                    }
                }
                Kind::MovRegReg(w) => {
                    let v = self.reg(w, op.reg);
                    self.set_reg(w, op.rm, v);
                }
                Kind::MovRegImm(w) => {
                    let v = self.constant(op.imm);
                    self.set_reg(w, op.rm, v);
                }
                Kind::AluRegReg(operation, w) => {
                    let (a, b) = (self.reg(w, op.rm), self.reg(w, op.reg));
                    let r = self.alu(operation, w, a, b);
                    if operation < CMP {
                        self.set_reg(w, op.rm, r);
                    }
                }
                Kind::AluRegImm(operation, w) => {
                    let (a, b) = (self.reg(w, op.rm), self.constant(op.imm));
                    let r = self.alu(operation, w, a, b);
                    if operation < CMP {
                        self.set_reg(w, op.rm, r);
                    }
                }
                Kind::UnaryReg(operation, w) => {
                    let a = self.reg(w, op.rm);
                    let r = self.unary(operation, w, a);
                    self.set_reg(w, op.rm, r);
                }
                Kind::Lea(w) => {
                    let v = self.offset(op);
                    self.set_reg(w, op.reg, v);
                }
                Kind::ExtendReg(signed, from, to) => {
                    let v = self.reg(from, op.rm);
                    let v = if signed { self.sign_extend(from, v) } else { v };
                    self.set_reg(to, op.reg, v);
                }
                Kind::MovRegMem(w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, false, |t, at| {
                        let v = t.get(w, at);
                        t.set_reg(w, op.reg, v);
                    });
                }
                Kind::ExtendMem(signed, from, to) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, from, false, |t, at| {
                        let v = t.get(from, at);
                        let v = if signed { t.sign_extend(from, v) } else { v };
                        t.set_reg(to, op.reg, v);
                    });
                }
                Kind::MovMemReg(w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, true, |t, at| {
                        let v = t.reg(w, op.reg);
                        t.put(w, at, v);
                    });
                }
                Kind::MovMemImm(w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, true, |t, at| {
                        let v = t.constant(op.imm);
                        t.put(w, at, v);
                    });
                }
                Kind::AluRegMem(operation, w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, false, |t, at| {
                        let (a, b) = (t.reg(w, op.reg), t.get(w, at));
                        let r = t.alu(operation, w, a, b);
                        if operation < CMP {
                            t.set_reg(w, op.reg, r);
                        }
                    });
                }
                Kind::AluMemReg(operation, w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, false, |t, at| {
                        let (a, b) = (t.get(w, at), t.reg(w, op.reg));
                        t.alu(operation, w, a, b);
                    });
                }
                Kind::AluMemImm(operation, w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, false, |t, at| {
                        let (a, b) = (t.get(w, at), t.constant(op.imm));
                        t.alu(operation, w, a, b);
                    });
                }
                Kind::PushReg(w) | Kind::PushImm(w) => {
                    let offset = self.stack_top(0u32.wrapping_sub(w));
                    self.with_memory(item, i, SEG_SS as u8, offset, w, true, |t, at| {
                        let v = if item.kind == Kind::PushImm(w) {
                            t.constant(op.imm)
                        } else {
                            t.reg(w, op.rm)
                        };
                        t.put(w, at, v);
                        t.move_sp(0u32.wrapping_sub(w));
                    });
                }
                Kind::PopReg(w) => {
                    let offset = self.stack_top(0);
                    self.with_memory(item, i, SEG_SS as u8, offset, w, false, |t, at| {
                        let v = t.get(w, at);
                        t.move_sp(w);
                        t.set_reg(w, op.rm, v);
                    });
                }
                Kind::GoOn => {
                    self.jump(i, op.imm, op.mask, op.scale, false);
                    return;
                }
                Kind::Jmp => {
                    self.jump(i, op.imm, op.mask, op.reg, true);
                    return;
                }
                Kind::Jcc(cc) => {
                    self.branch(i, op, cc);
                    return;
                }
                Kind::CmpRegRegJcc(operation, cc) => {
                    let (a, b) = (self.reg(4, op.rm), self.reg(4, op.index));
                    self.alu(operation, 4, a, b);
                    self.branch(i, op, cc);
                    return;
                }
                Kind::CmpRegImmJcc(operation, cc) => {
                    let (a, b) = (self.reg(4, op.rm), self.constant(op.disp));
                    self.alu(operation, 4, a, b);
                    self.branch(i, op, cc);
                    return;
                }
            }
        }
        // As the loop over the handlers: all of them said NEXT
        self.leave(NEXT, 0);
    }

    fn constant(&mut self, v: u32) -> Value {
        self.fb.ins().iconst(I32, i64::from(v as i32))
    }

    fn load(&mut self, at: i32) -> Value {
        self.fb.ins().load(I32, flags(), self.cpu, at)
    }

    fn store(&mut self, v: Value, at: i32) {
        self.fb.ins().store(flags(), v, self.cpu, at);
    }

    fn and(&mut self, v: Value, mask: u32) -> Value {
        if mask == u32::MAX {
            return v;
        }
        let mask = self.constant(mask);
        self.fb.ins().band(v, mask)
    }

    fn shift_left(&mut self, v: Value, n: u32) -> Value {
        if n == 0 {
            return v;
        }
        let n = self.constant(n);
        self.fb.ins().ishl(v, n)
    }

    fn shift_right(&mut self, v: Value, n: u32) -> Value {
        if n == 0 {
            return v;
        }
        let n = self.constant(n);
        self.fb.ins().ushr(v, n)
    }

    fn register(&self, n: usize) -> i32 {
        self.layout.r + 4 * n as i32
    }

    /// `Cpu8086::reg`
    fn reg(&mut self, w: u32, n: u8) -> Value {
        match w {
            1 => {
                let v = self.load(self.register(n as usize & 3));
                let v = self.shift_right(v, (n as u32 & 4) << 1);
                self.and(v, 0xFF)
            }
            2 => {
                let v = self.load(self.register(n as usize & 15));
                self.and(v, 0xFFFF)
            }
            _ => self.load(self.register(n as usize & 15)),
        }
    }

    /// `Cpu8086::set_reg`
    fn set_reg(&mut self, w: u32, n: u8, v: Value) {
        match w {
            1 => {
                let shift = (n as u32 & 4) << 1;
                let at = self.register(n as usize & 3);
                let old = self.load(at);
                let kept = self.and(old, !(0xFF << shift));
                let v = self.and(v, 0xFF);
                let v = self.shift_left(v, shift);
                let v = self.fb.ins().bor(kept, v);
                self.store(v, at);
            }
            2 => {
                let at = self.register(n as usize & 7);
                let old = self.load(at);
                let kept = self.and(old, 0xFFFF_0000);
                let v = self.and(v, 0xFFFF);
                let v = self.fb.ins().bor(kept, v);
                self.store(v, at);
            }
            _ => self.store(v, self.register(n as usize & 7)),
        }
    }

    /// `Cpu8086::offset`
    fn offset(&mut self, op: &Op) -> Value {
        let base = self.load(self.register(op.base as usize & 15));
        let index = self.load(self.register(op.index as usize & 15));
        let index = self.shift_left(index, op.scale as u32 & 3);
        let v = self.fb.ins().iadd(base, index);
        let disp = self.constant(op.disp);
        let v = self.fb.ins().iadd(v, disp);
        self.and(v, op.mask)
    }

    /// `Cpu8086::stack_top`
    fn stack_top(&mut self, n: u32) -> Value {
        let sp = self.load(self.register(4));
        let n = self.constant(n);
        let v = self.fb.ins().iadd(sp, n);
        let mask = self.load(self.layout.stack_mask);
        self.fb.ins().band(v, mask)
    }

    /// `Cpu8086::moved_sp`, into the stack pointer
    fn move_sp(&mut self, n: u32) {
        let sp = self.load(self.register(4));
        let mask = self.load(self.layout.stack_mask);
        let n = self.constant(n);
        let moved = self.fb.ins().iadd(sp, n);
        let moved = self.fb.ins().band(moved, mask);
        let kept = self.fb.ins().band_not(sp, mask);
        let v = self.fb.ins().bor(kept, moved);
        self.store(v, self.register(4));
    }

    /// The operation of `item` on `w` bytes at `offset` of segment `seg`.
    /// When they are RAM that the page cache has for this kind of access, as
    /// `Cpu8086::load` and `Cpu8086::store` find out, `native` does it with
    /// their address. Otherwise the handler is called.
    #[allow(clippy::too_many_arguments)]
    fn with_memory(
        &mut self,
        item: &Item,
        i: usize,
        seg: u8,
        offset: Value,
        w: u32,
        write: bool,
        native: impl FnOnce(&mut Self, Value),
    ) {
        let seg = seg as i32 & 7;
        let w64 = i64::from(w);
        // Inside the segment: offset - start + w <= length
        let allowed = if write {
            self.layout.writable
        } else {
            self.layout.readable
        } + seg * size_of::<Offsets>() as i32;
        let start = self.load(allowed + offset_of!(Offsets, start) as i32);
        let length = self.fb.ins().load(
            I64,
            flags(),
            self.cpu,
            allowed + offset_of!(Offsets, length) as i32,
        );
        let from = self.fb.ins().isub(offset, start);
        let from = self.fb.ins().uextend(I64, from);
        let end = self.fb.ins().iadd_imm_s(from, w64);
        let inside = self
            .fb
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, end, length);
        // The page of the last byte is the one the cache has for the first
        let base = self.load(self.layout.seg + 4 * seg);
        let linear = self.fb.ins().iadd(base, offset);
        let page = self.shift_right(linear, 12);
        let page = self.and(page, TLB_SIZE as u32 - 1);
        let page = self.fb.ins().uextend(I64, page);
        let user = self.fb.ins().load(I64, flags(), self.cpu, self.layout.user);
        let page = self.fb.ins().bor(page, user);
        let page = self.fb.ins().imul_imm_s(page, size_of::<Page>() as i64);
        let pages = self
            .fb
            .ins()
            .load(I64, flags(), self.cpu, self.layout.pages);
        let page = self.fb.ins().iadd(pages, page);
        let field = if write {
            offset_of!(Page, write)
        } else {
            offset_of!(Page, read)
        };
        let known = self.fb.ins().load(I32, flags(), page, field as i32);
        let last = self.fb.ins().iadd_imm_s(linear, w64 - 1);
        let last = self.and(last, 0xFFFF_F000);
        let hit = self.fb.ins().icmp(IntCC::Equal, known, last);
        // Inside the RAM
        let add = self
            .fb
            .ins()
            .load(I32, flags(), page, offset_of!(Page, add) as i32);
        let at = self.fb.ins().iadd(linear, add);
        let at = self.fb.ins().uextend(I64, at);
        let end = self.fb.ins().iadd_imm_s(at, w64);
        let size = self
            .fb
            .ins()
            .load(I64, flags(), self.cpu, self.layout.ram_len);
        let fits = self
            .fb
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, end, size);
        let ram = self.fb.ins().load(I64, flags(), self.cpu, self.layout.ram);
        let at = self.fb.ins().iadd(ram, at);
        let fast = self.fb.ins().band(inside, hit);
        let fast = self.fb.ins().band(fast, fits);
        let (quick, slow, on) = (
            self.fb.create_block(),
            self.fb.create_block(),
            self.fb.create_block(),
        );
        self.fb.set_cold_block(slow);
        self.fb.ins().brif(fast, quick, &[], slow, &[]);
        self.fb.switch_to_block(slow);
        let flow = self.call(item);
        let out = self.fb.create_block();
        self.fb.ins().brif(flow, out, &[], on, &[]);
        self.fb.switch_to_block(out);
        let index = self.fb.ins().iconst(I64, (i as i64) << 8);
        let result = self.fb.ins().bor(flow, index);
        self.give(result);
        self.fb.switch_to_block(quick);
        native(self, at);
        self.fb.ins().jump(on, &[]);
        self.fb.switch_to_block(on);
    }

    /// `w` bytes of RAM at the host address `at`
    fn get(&mut self, w: u32, at: Value) -> Value {
        match w {
            1 => self.fb.ins().uload8(I32, flags(), at, 0),
            2 => self.fb.ins().uload16(I32, flags(), at, 0),
            _ => self.fb.ins().load(I32, flags(), at, 0),
        }
    }

    fn put(&mut self, w: u32, at: Value, v: Value) {
        match w {
            1 => self.fb.ins().istore8(flags(), v, at, 0),
            2 => self.fb.ins().istore16(flags(), v, at, 0),
            _ => self.fb.ins().store(flags(), v, at, 0),
        };
    }

    fn sign_extend(&mut self, w: u32, v: Value) -> Value {
        match w {
            1 => {
                let v = self.fb.ins().ireduce(I8, v);
                self.fb.ins().sextend(I32, v)
            }
            2 => {
                let v = self.fb.ins().ireduce(cranelift_codegen::ir::types::I16, v);
                self.fb.ins().sextend(I32, v)
            }
            _ => v,
        }
    }

    /// `Cpu8086::set_result`
    fn set_result(&mut self, w: u32, r: Value) {
        let r = self.sign_extend(w, r);
        self.store(r, self.layout.zero);
        self.store(r, self.layout.sign);
    }

    /// `Cpu8086::set_carries`
    fn set_carries(&mut self, w: u32, c: Value) {
        let v = match w {
            1 | 2 => {
                let high = self.shift_left(c, 32 - 8 * w);
                let low = self.and(c, 8);
                self.fb.ins().bor(high, low)
            }
            _ => c,
        };
        self.store(v, self.layout.carry);
    }

    /// `Cpu8086::cf`
    fn cf(&mut self) -> Value {
        let carry = self.load(self.layout.carry);
        self.shift_right(carry, 31)
    }

    /// `Cpu8086::alu`
    fn alu(&mut self, operation: u32, w: u32, a: Value, b: Value) -> Value {
        let r = match operation {
            ADD => self.fb.ins().iadd(a, b),
            ADC => {
                let cf = self.cf();
                let r = self.fb.ins().iadd(a, b);
                self.fb.ins().iadd(r, cf)
            }
            SUB | CMP => self.fb.ins().isub(a, b),
            SBB => {
                let cf = self.cf();
                let r = self.fb.ins().isub(a, b);
                self.fb.ins().isub(r, cf)
            }
            OR => self.fb.ins().bor(a, b),
            AND | TEST => self.fb.ins().band(a, b),
            _ => self.fb.ins().bxor(a, b),
        };
        match operation {
            ADD | ADC => {
                // a & b | (a | b) & !r
                let both = self.fb.ins().band(a, b);
                let either = self.fb.ins().bor(a, b);
                let not = self.fb.ins().bnot(r);
                let either = self.fb.ins().band(either, not);
                let c = self.fb.ins().bor(both, either);
                self.set_carries(w, c);
            }
            SUB | CMP | SBB => {
                // !a & b | !(a ^ b) & r
                let not = self.fb.ins().bnot(a);
                let borrow = self.fb.ins().band(not, b);
                let differ = self.fb.ins().bxor(a, b);
                let same = self.fb.ins().bnot(differ);
                let same = self.fb.ins().band(same, r);
                let c = self.fb.ins().bor(borrow, same);
                self.set_carries(w, c);
            }
            _ => {
                let zero = self.constant(0);
                self.store(zero, self.layout.carry);
            }
        }
        self.set_result(w, r);
        self.and(r, width_mask(w))
    }

    /// `Cpu8086::unary`
    fn unary(&mut self, operation: u32, w: u32, a: Value) -> Value {
        match operation {
            INC | DEC => {
                let one = self.constant(1);
                let r = if operation == INC {
                    self.fb.ins().iadd(a, one)
                } else {
                    self.fb.ins().isub(a, one)
                };
                let r = self.and(r, width_mask(w));
                let changed = if operation == INC { r } else { a };
                let top = self.constant(1 << (w * 8 - 1));
                let of = self.fb.ins().icmp(IntCC::Equal, changed, top);
                let of = self.fb.ins().uextend(I32, of);
                let low = self.and(changed, 15);
                let zero = self.constant(0);
                let af = self.fb.ins().icmp(IntCC::Equal, low, zero);
                let af = self.fb.ins().uextend(I32, af);
                // cf << 31 | (cf ^ of) << 30 | af << 3
                let cf = self.cf();
                let high = self.shift_left(cf, 31);
                let middle = self.fb.ins().bxor(cf, of);
                let middle = self.shift_left(middle, 30);
                let af = self.shift_left(af, 3);
                let carry = self.fb.ins().bor(high, middle);
                let carry = self.fb.ins().bor(carry, af);
                self.store(carry, self.layout.carry);
                self.set_result(w, r);
                r
            }
            NOT => {
                let r = self.fb.ins().bnot(a);
                self.and(r, width_mask(w))
            }
            _ => {
                debug_assert_eq!(operation, NEG);
                let zero = self.constant(0);
                self.alu(SUB, w, zero, a)
            }
        }
    }

    /// `Cpu8086::condition` for an even condition code (the odd ones are
    /// their opposites)
    fn condition(&mut self, cc: u32) -> Value {
        let zero = self.constant(0);
        let negative = |t: &mut Self, v: Value| t.fb.ins().icmp(IntCC::SignedLessThan, v, zero);
        let overflow = |t: &mut Self| {
            let carry = t.load(t.layout.carry);
            let shifted = t.shift_left(carry, 1);
            t.fb.ins().bxor(carry, shifted)
        };
        let is_zero = |t: &mut Self| {
            let v = t.load(t.layout.zero);
            t.fb.ins().icmp(IntCC::Equal, v, zero)
        };
        match cc >> 1 {
            0 => {
                let of = overflow(self);
                negative(self, of)
            }
            1 => {
                let carry = self.load(self.layout.carry);
                negative(self, carry)
            }
            2 => is_zero(self),
            3 => {
                let carry = self.load(self.layout.carry);
                let below = negative(self, carry);
                let equal = is_zero(self);
                self.fb.ins().bor(below, equal)
            }
            4 => {
                let sign = self.load(self.layout.sign);
                negative(self, sign)
            }
            6 | 7 => {
                let of = overflow(self);
                let sign = self.load(self.layout.sign);
                let v = self.fb.ins().bxor(of, sign);
                let less = negative(self, v);
                if cc >> 1 == 6 {
                    less
                } else {
                    let equal = is_zero(self);
                    self.fb.ins().bor(less, equal)
                }
            }
            _ => unreachable!("parity is left to the handler"),
        }
    }

    /// `Cpu8086::branch` on condition code `cc`. Ends the block.
    fn branch(&mut self, i: usize, op: &Op, cc: u32) {
        let holds = self.condition(cc);
        let (yes, no) = (self.fb.create_block(), self.fb.create_block());
        if cc & 1 == 0 {
            self.fb.ins().brif(holds, yes, &[], no, &[]);
        } else {
            self.fb.ins().brif(holds, no, &[], yes, &[]);
        }
        self.fb.switch_to_block(yes);
        self.jump(i, op.imm, op.mask, op.reg, true);
        self.fb.switch_to_block(no);
        self.jump(i, op.next as u32, u32::MAX, op.scale, false);
    }

    /// `Cpu8086::jump_relative`, after `Cpu8086::may_jump_relative` if
    /// `checked`. Ends the block.
    fn jump(&mut self, i: usize, to: u32, mask: u32, link: u8, checked: bool) {
        let to_constant = to;
        let ip = self.load(self.layout.ip);
        let to = self.constant(to);
        let to = self.fb.ins().iadd(ip, to);
        let target = self.and(to, mask);
        if checked {
            let wide = self.fb.ins().uextend(I64, target);
            let end = self
                .fb
                .ins()
                .load(I64, flags(), self.cpu, self.layout.code_end);
            let inside = self.fb.ins().icmp(IntCC::UnsignedLessThan, wide, end);
            let (go, bail) = (self.fb.create_block(), self.fb.create_block());
            self.fb.set_cold_block(bail);
            self.fb.ins().brif(inside, go, &[], bail, &[]);
            self.fb.switch_to_block(bail);
            self.leave(BAIL, i);
            self.fb.switch_to_block(go);
        }
        if let (Some(head), 0) = (self.head, to_constant) {
            // To its own start: go around, unless this was the last round
            // or the address wrapped
            let one = self.fb.ins().iconst(I64, 1);
            let left = self.fb.ins().isub(self.rounds, one);
            let more = self.fb.ins().icmp_imm_u(IntCC::NotEqual, left, 0);
            let changed = self
                .fb
                .ins()
                .load(I8, flags(), self.cpu, self.layout.code_changed);
            let same = self.fb.ins().icmp_imm_u(IntCC::Equal, changed, 0);
            let more = self.fb.ins().band(more, same);
            let around = if mask == u32::MAX {
                more
            } else {
                let same = self.fb.ins().icmp(IntCC::Equal, target, ip);
                self.fb.ins().band(more, same)
            };
            let out = self.fb.create_block();
            self.fb.ins().brif(around, head, &[left.into()], out, &[]);
            self.fb.switch_to_block(out);
        }
        let known = self.fb.ins().iconst(I64, i64::from(link));
        let link = if mask == u32::MAX {
            known
        } else {
            let none = self.fb.ins().iconst(I64, 2);
            let same = self.fb.ins().icmp(IntCC::Equal, target, to);
            self.fb.ins().select(same, known, none)
        };
        self.fb
            .ins()
            .store(flags(), link, self.cpu, self.layout.link);
        self.store(target, self.layout.ip);
        self.leave(JUMP, i);
    }

    fn call(&mut self, item: &Item) -> Value {
        let callee = self.fb.ins().iconst(I64, self.layout.call as i64);
        let op = self.fb.ins().iconst(I64, item.at as i64);
        let handler = self.fb.ins().iconst(I64, item.handler as i64);
        let call = self
            .fb
            .ins()
            .call_indirect(self.call, callee, &[self.cpu, op, handler]);
        self.fb.inst_results(call)[0]
    }

    /// Leave the block unless the handler said NEXT; `last`: in any case
    fn after_call(&mut self, flow: Value, i: usize, last: bool) {
        let index = self.fb.ins().iconst(I64, (i as i64) << 8);
        if last {
            // NEXT belongs to the first operation, as in the loop
            let zero = self.fb.ins().iconst(I64, 0);
            let next = self.fb.ins().icmp(IntCC::Equal, flow, zero);
            let index = self.fb.ins().select(next, zero, index);
            let result = self.fb.ins().bor(flow, index);
            self.give(result);
            return;
        }
        let (out, on) = (self.fb.create_block(), self.fb.create_block());
        self.fb.ins().brif(flow, out, &[], on, &[]);
        self.fb.switch_to_block(out);
        let result = self.fb.ins().bor(flow, index);
        self.give(result);
        self.fb.switch_to_block(on);
    }

    fn leave(&mut self, flow: Flow, i: usize) {
        let result = self.fb.ins().iconst(I64, i64::from(flow) | (i as i64) << 8);
        self.give(result);
    }

    /// Return `result` and the rounds left
    fn give(&mut self, result: Value) {
        let rounds = self.fb.ins().ishl_imm_u(self.rounds, 32);
        let result = self.fb.ins().bor(result, rounds);
        self.fb.ins().return_(&[result]);
    }
}
