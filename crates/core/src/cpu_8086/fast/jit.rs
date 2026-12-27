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
//! The code of a block ends with a jump to the code of the next block when
//! the run loop would go on to that block: see [`Native`].
//!
//! Code is compiled on a background thread. Until it arrives the handlers
//! run the block, so nothing depends on when that is.

use super::ops::{ADC, ADD, AND, CMP, DEC, INC, NEG, NOT, OR, SBB, SUB, TEST};
use super::*;
use crate::codegen::{CodeSpace, Compiler};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::types::{I32, I64, I8};
use cranelift_codegen::ir::{AbiParam, InstBuilder, MemFlagsData, SigRef, Signature, Value};
use cranelift_codegen::isa::CallConv;
use cranelift_frontend::{FunctionBuilder, Variable};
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

/// The way into native code: `(cpu, code of a block) -> flow | index of the
/// operation that gave it << 8`
///
/// The code of a block goes on to the code of the next one by itself when
/// the run loop would do the same: the time is not up, no code was changed,
/// and the block has a link to a block that has code. So the result is
/// about the block that `Fast::current` names, and `Fast::run_cycles` is
/// the time before that block.
pub(super) type Native = unsafe extern "C" fn(*mut u8, usize) -> u64;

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
    AluMemReg(u32, u32),
    AluMemImm(u32, u32),
    UnaryMem(u32, u32),
    /// SHL (4), SHR (5) and SAR (7) by an immediate
    ShiftRegImm(u32, u32),
    ShiftMemImm(u32, u32),
    PushReg(u32),
    PushImm(u32),
    PopReg(u32),
    /// CALL and RET within the segment
    CallNear(u32),
    RetNear(u32),
    /// JMP and CALL to the address in a register or in memory
    JmpReg(u32),
    JmpMem(u32),
    CallReg(u32),
    CallMem(u32),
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
    run_cycles: i32,
    extra_cycles: i32,
    budget: i32,
    current: i32,
    /// The blocks: where they are and how many
    block_base: i32,
    block_count: i32,
    /// `Blocks::lookup`, the mode bits of the block keys and where the key
    /// is in a block
    lookup: i32,
    mode: i32,
    block_key: i32,
    /// The size of a block, and where things are in it
    block_size: i32,
    block_links: i32,
    block_generation: i32,
    block_native: i32,
    block_len: i32,
    /// [`call_handler`] for this `M`
    call: usize,
}

pub(super) struct Jit {
    /// A [`Native`]
    pub(super) enter: usize,
    _stubs: CodeSpace,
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
            run_cycles: at(offset_of!(Fast<M>, run_cycles)),
            extra_cycles: at(offset_of!(Fast<M>, extra_cycles)),
            budget: at(offset_of!(Fast<M>, budget)),
            current: at(offset_of!(Fast<M>, current)),
            block_base: at(offset_of!(Fast<M>, block_base)),
            block_count: at(offset_of!(Fast<M>, block_count)),
            lookup: at(offset_of!(Fast<M>, lookup)),
            mode: at(offset_of!(Fast<M>, mode)),
            block_key: offset_of!(Block<M>, key) as i32,
            block_size: size_of::<Block<M>>() as i32,
            block_links: offset_of!(Block<M>, links) as i32,
            block_generation: offset_of!(Block<M>, generation) as i32,
            block_native: offset_of!(Block<M>, native) as i32,
            block_len: offset_of!(Block<M>, len) as i32,
            call: call_handler::<M> as *const () as usize,
        };
        let compiler = Compiler::start("x86-jit", CODE_SPACE, move |space, request| {
            compile(space, layout, request)
        })?;
        // The way in is never thrown away, so it has memory of its own
        let mut stubs = CodeSpace::new(1 << 16)?;
        let mut signature = Signature::new(stubs.convention()?);
        signature.params = vec![AbiParam::new(I64); 2];
        signature.returns.push(AbiParam::new(I64));
        let enter = stubs.define_stub(signature, |fb, p| {
            let block = fb.import_signature(block_signature());
            let call = fb.ins().call_indirect(block, p[1], &[p[0]]);
            let result = fb.inst_results(call)[0];
            fb.ins().return_(&[result]);
        })?;
        if !stubs.finish() {
            return None;
        }
        let enter = stubs.address(enter)?;
        Some(Box::new(Self {
            enter,
            _stubs: stubs,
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
    // looks at between two blocks, but for the time and the mark of changed
    // code, so a jump to its own start can stay in the code. A jump to the
    // start has distance 0.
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
    };
    let Some(host) = space.convention() else {
        return (reply, None);
    };
    let code = space.define(block_signature(), |mut fb, config| {
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        let cpu = fb.block_params(entry)[0];
        let current = fb.ins().iconst(I32, i64::from(request.block as i32));
        fb.ins().store(flags(), current, cpu, layout.current);
        // A block that goes around keeps the time before the round at hand
        // in a register, and stores it when it leaves
        let mut head = None;
        let slots: [Variable; SLOTS] = std::array::from_fn(|_| fb.declare_var(I32));
        if loops {
            let block = fb.create_block();
            fb.append_block_param(block, I32);
            for (slot, variable) in slots.iter().enumerate() {
                if KEPT & 1 << slot != 0 {
                    let at = match slot {
                        16 => layout.zero,
                        17 => layout.sign,
                        18 => layout.carry,
                        _ => layout.r + 4 * slot as i32,
                    };
                    let v = fb.ins().load(I32, flags(), cpu, at);
                    fb.def_var(*variable, v);
                }
            }
            let before = fb.ins().load(I32, flags(), cpu, layout.run_cycles);
            fb.ins().jump(block, &[before.into()]);
            fb.switch_to_block(block);
            head = Some((block, fb.block_params(block)[0]));
        }
        let block = fb.import_signature(block_signature());
        let mut call = Signature::new(host);
        call.params = vec![AbiParam::new(I64); 3];
        call.returns.push(AbiParam::new(I64));
        let call = fb.import_signature(call);
        let mut translator = Translator {
            fb,
            cpu,
            layout,
            call,
            block,
            n: request.block,
            cycles: 0,
            head,
            slots,
            loaded: if loops { KEPT } else { 0 },
            dirty: if loops { KEPT } else { 0 },
            around: loops,
        };
        translator.block(&request.items);
        translator.fb.seal_all_blocks();
        translator.fb.finalize(config);
    });
    (reply, code)
}

/// The code of a block: `(cpu) -> flow | index of the operation << 8`, with
/// the calling convention that lets one block end with a jump to the next
fn block_signature() -> Signature {
    let mut signature = Signature::new(CallConv::Tail);
    signature.params.push(AbiParam::new(I64));
    signature.returns.push(AbiParam::new(I64));
    signature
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
    block: SigRef,
    /// The number of the block
    n: u32,
    /// The clock cycles of the block up to and with the operation at hand
    cycles: u32,
    /// Where a block that goes around starts again, and the time before the
    /// round at hand
    head: Option<(cranelift_codegen::ir::Block, Value)>,
    /// The registers and the lazy flags, which are kept in variables
    /// between the operations of a block: [`Translator::slot`] numbers them
    slots: [Variable; SLOTS],
    /// The slots whose variable has the value, and those whose value is not
    /// in the memory of the CPU yet
    loaded: u32,
    dirty: u32,
    /// In a block that goes around, the eight registers and the flags are
    /// in their variables all the time, from before the first round, and
    /// all of them are stored on every way out
    around: bool,
}

/// The slots that a block that goes around keeps: registers 0 to 7 and the
/// flags
const KEPT: u32 = 0x7_00FF;

/// 16 registers, then zero, sign and carry
const SLOTS: usize = 19;

impl Translator<'_> {
    /// The slot of what is at `at` in the CPU
    fn slot(&self, at: i32) -> Option<usize> {
        let l = &self.layout;
        let slot = if at >= l.r && at < l.r + 64 && (at - l.r) % 4 == 0 {
            ((at - l.r) / 4) as usize
        } else {
            16 + [l.zero, l.sign, l.carry]
                .iter()
                .position(|&flag| flag == at)?
        };
        // The rest stays in memory in a block that goes around
        (!self.around || KEPT & 1 << slot != 0).then_some(slot)
    }

    fn slot_at(&self, slot: usize) -> i32 {
        let l = &self.layout;
        match slot {
            16 => l.zero,
            17 => l.sign,
            18 => l.carry,
            _ => l.r + 4 * slot as i32,
        }
    }

    /// Store what the memory of the CPU does not have yet. The variables
    /// stay as they are: this is also for a way out of the block that the
    /// rest of the code does not take.
    fn flush(&mut self) {
        for slot in 0..SLOTS {
            if self.dirty & 1 << slot != 0 {
                let v = self.fb.use_var(self.slots[slot]);
                let at = self.slot_at(slot);
                self.fb.ins().store(flags(), v, self.cpu, at);
            }
        }
    }

    /// Before something else reads and writes the memory of the CPU: store
    /// everything, and take nothing for known afterwards
    fn forget(&mut self) {
        self.flush();
        if !self.around {
            self.dirty = 0;
            self.loaded = 0;
        }
    }

    fn block(&mut self, items: &[Item]) {
        for (i, item) in items.iter().enumerate() {
            let op = &item.op;
            self.cycles = u32::from(op.cycles);
            match item.kind {
                Kind::Call => {
                    self.forget();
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
                    let write = operation < CMP;
                    self.with_memory(item, i, op.seg, offset, w, write, |t, at| {
                        let (a, b) = (t.get(w, at), t.reg(w, op.reg));
                        let r = t.alu(operation, w, a, b);
                        if write {
                            t.put(w, at, r);
                        }
                    });
                }
                Kind::AluMemImm(operation, w) => {
                    let offset = self.offset(op);
                    let write = operation < CMP;
                    self.with_memory(item, i, op.seg, offset, w, write, |t, at| {
                        let (a, b) = (t.get(w, at), t.constant(op.imm));
                        let r = t.alu(operation, w, a, b);
                        if write {
                            t.put(w, at, r);
                        }
                    });
                }
                Kind::ShiftRegImm(operation, w) => {
                    let a = self.reg(w, op.rm);
                    let r = self.shift(operation, w, a, op.imm);
                    self.set_reg(w, op.rm, r);
                }
                Kind::ShiftMemImm(operation, w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, true, |t, at| {
                        let a = t.get(w, at);
                        let r = t.shift(operation, w, a, op.imm);
                        t.put(w, at, r);
                    });
                }
                Kind::UnaryMem(operation, w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, true, |t, at| {
                        let a = t.get(w, at);
                        let r = t.unary(operation, w, a);
                        t.put(w, at, r);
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
                Kind::CallNear(w) => {
                    // The handler, which is called if the stack is no plain
                    // RAM, never says NEXT
                    self.jump_check(i, op.imm, op.mask);
                    let offset = self.stack_top(0u32.wrapping_sub(w));
                    self.with_memory(item, i, SEG_SS as u8, offset, w, true, |t, at| {
                        let ip = t.load(t.layout.ip);
                        let next = t.constant(op.next as u32);
                        let back = t.fb.ins().iadd(ip, next);
                        t.put(w, at, back);
                        t.move_sp(0u32.wrapping_sub(w));
                        t.jump(i, op.imm, op.mask, op.reg, false);
                        let dead = t.fb.create_block();
                        t.fb.switch_to_block(dead);
                        (t.loaded, t.dirty) = (0, 0);
                    });
                    self.leave(NEXT, 0);
                    return;
                }
                Kind::RetNear(w) => {
                    let offset = self.stack_top(0);
                    self.with_memory(item, i, SEG_SS as u8, offset, w, false, |t, at| {
                        let to = t.get(w, at);
                        t.may_go(i, to);
                        t.move_sp(w.wrapping_add(op.imm));
                        t.go(i, to);
                    });
                    self.leave(NEXT, 0);
                    return;
                }
                Kind::JmpReg(w) => {
                    let to = self.reg(w, op.rm);
                    self.may_go(i, to);
                    self.go(i, to);
                    self.leave(NEXT, 0);
                    return;
                }
                Kind::JmpMem(w) => {
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, false, |t, at| {
                        let to = t.get(w, at);
                        t.may_go(i, to);
                        t.go(i, to);
                    });
                    self.leave(NEXT, 0);
                    return;
                }
                Kind::CallReg(w) => {
                    let to = self.reg(w, op.rm);
                    self.may_go(i, to);
                    self.push_back(item, i, w, to);
                    self.leave(NEXT, 0);
                    return;
                }
                Kind::CallMem(w) => {
                    // The handler does all of it, if either place is no
                    // plain RAM: nothing has changed before
                    let offset = self.offset(op);
                    self.with_memory(item, i, op.seg, offset, w, false, |t, at| {
                        let to = t.get(w, at);
                        t.may_go(i, to);
                        t.push_back(item, i, w, to);
                    });
                    self.leave(NEXT, 0);
                    return;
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
        let Some(slot) = self.slot(at) else {
            return self.fb.ins().load(I32, flags(), self.cpu, at);
        };
        if self.loaded & 1 << slot == 0 {
            let v = self.fb.ins().load(I32, flags(), self.cpu, at);
            self.fb.def_var(self.slots[slot], v);
            self.loaded |= 1 << slot;
        }
        self.fb.use_var(self.slots[slot])
    }

    fn store(&mut self, v: Value, at: i32) {
        let Some(slot) = self.slot(at) else {
            self.fb.ins().store(flags(), v, self.cpu, at);
            return;
        };
        self.fb.def_var(self.slots[slot], v);
        self.loaded |= 1 << slot;
        self.dirty |= 1 << slot;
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
        let before = (self.loaded, self.dirty);
        self.fb.switch_to_block(quick);
        native(self, at);
        self.fb.ins().jump(on, &[]);
        let after = (self.loaded, self.dirty);
        // The handler works on the memory of the CPU. What the variables
        // have after the other way is read again after it.
        self.fb.switch_to_block(slow);
        (self.loaded, self.dirty) = before;
        self.flush();
        let flow = self.call(item);
        let (out, again) = (self.fb.create_block(), self.fb.create_block());
        self.fb.ins().brif(flow, out, &[], again, &[]);
        self.fb.switch_to_block(out);
        let index = self.fb.ins().iconst(I64, (i as i64) << 8);
        let result = self.fb.ins().bor(flow, index);
        self.dirty = 0;
        self.give(result);
        self.fb.switch_to_block(again);
        for slot in 0..SLOTS {
            if after.0 & 1 << slot != 0 {
                let from = self.slot_at(slot);
                let v = self.fb.ins().load(I32, flags(), self.cpu, from);
                self.fb.def_var(self.slots[slot], v);
            }
        }
        self.fb.ins().jump(on, &[]);
        self.fb.switch_to_block(on);
        (self.loaded, self.dirty) = after;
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

    /// `Cpu8086::shift` for SHL, SHR and SAR by `count`, which is 1 to 31
    fn shift(&mut self, operation: u32, w: u32, v: Value, count: u32) -> Value {
        let (bits, mask) = (w * 8, width_mask(w));
        let top = bits - 1;
        // What `carry_count` says
        let carry_count = if w == 1 && count > 8 && count.is_multiple_of(8) {
            8
        } else {
            count
        };
        let (r, cf, of) = match operation {
            5 => {
                let cf = self.shift_right(v, carry_count - 1);
                let r = self.shift_right(v, count);
                let high = self.shift_right(r, top);
                let next = self.shift_right(r, top - 1);
                let of = self.fb.ins().bxor(high, next);
                self.set_result(w, r);
                (r, cf, of)
            }
            7 => {
                let s = self.sign_extend(w, v);
                let r = self.fb.ins().sshr_imm_u(s, i64::from(count));
                let cf = self.fb.ins().sshr_imm_u(s, i64::from(count - 1));
                self.set_result(w, r);
                (self.and(r, mask), cf, self.constant(0))
            }
            _ => {
                let wide = self.fb.ins().uextend(I64, v);
                let r = self.fb.ins().ishl_imm_u(wide, i64::from(count));
                let r = self.fb.ins().ireduce(I32, r);
                let r = self.and(r, mask);
                let cf = self.fb.ins().ishl_imm_u(wide, i64::from(carry_count));
                let cf = self.fb.ins().ushr_imm_u(cf, i64::from(bits));
                let cf = self.fb.ins().ireduce(I32, cf);
                let cf = self.and(cf, 1);
                let high = self.shift_right(r, top);
                let of = self.fb.ins().bxor(cf, high);
                self.set_result(w, r);
                (r, cf, of)
            }
        };
        // `Cpu8086::set_cf_of`: AF is kept
        let cf = self.and(cf, 1);
        let of = self.and(of, 1);
        let both = self.fb.ins().bxor(cf, of);
        let high = self.shift_left(cf, 31);
        let middle = self.shift_left(both, 30);
        let before = self.load(self.layout.carry);
        let af = self.and(before, 8);
        let carry = self.fb.ins().bor(high, middle);
        let carry = self.fb.ins().bor(carry, af);
        self.store(carry, self.layout.carry);
        r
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

    /// `Cpu8086::may_jump_relative`: leave with BAIL unless the target is in
    /// the code segment
    fn jump_check(&mut self, i: usize, to: u32, mask: u32) {
        let ip = self.load(self.layout.ip);
        let to = self.constant(to);
        let to = self.fb.ins().iadd(ip, to);
        let target = self.and(to, mask);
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

    /// `Cpu8086::jump_relative`, after `Cpu8086::may_jump_relative` if
    /// `checked`. Ends the block.
    fn jump(&mut self, i: usize, to: u32, mask: u32, link: u8, checked: bool) {
        if checked {
            self.jump_check(i, to, mask);
        }
        // The block ends here, on this way: everything goes to the memory
        // of the CPU, where the next block and the run loop look for it
        // A block that goes around keeps it all at hand for the next round.
        let before = (self.loaded, self.dirty);
        let around = self.head.is_some() && to == 0;
        if !around {
            self.flush();
            self.dirty = 0;
        }
        let to_constant = to;
        let ip = self.load(self.layout.ip);
        let to = self.constant(to);
        let to = self.fb.ins().iadd(ip, to);
        let target = self.and(to, mask);
        // What the run loop looks at before it goes on to the next block:
        // the time is not up, and no code was changed. Only handlers that
        // native code has no part in add time of their own or change code,
        // and a block that goes around has none of them.
        let (now, mut early) = self.time();
        if mask != u32::MAX {
            // An address that wrapped has no link
            let direct = self.fb.ins().icmp(IntCC::Equal, target, to);
            early = self.fb.ins().band(early, direct);
        }
        if let (Some((head, _)), 0) = (self.head, to_constant) {
            // To its own start: go around
            let out = self.fb.create_block();
            self.fb.ins().brif(early, head, &[now.into()], out, &[]);
            self.fb.switch_to_block(out);
            self.flush();
            self.dirty = 0;
        }
        let on = self.unchanged(early);
        let known = self.fb.ins().iconst(I64, i64::from(link));
        let link_now = if mask == u32::MAX {
            known
        } else {
            let none = self.fb.ins().iconst(I64, 2);
            let same = self.fb.ins().icmp(IntCC::Equal, target, to);
            self.fb.ins().select(same, known, none)
        };
        self.fb
            .ins()
            .store(flags(), link_now, self.cpu, self.layout.link);
        self.store(target, self.layout.ip);
        if link < 2 {
            self.chain(i, usize::from(link), on, now, target);
        } else {
            self.leave(JUMP, i);
        }
        (self.loaded, self.dirty) = before;
    }

    /// `Cpu8086::may_jump`: leave with BAIL unless `to` is in the code
    /// segment
    fn may_go(&mut self, i: usize, to: Value) {
        let wide = self.fb.ins().uextend(I64, to);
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

    /// `Cpu8086::jump_to`, and on to the code of the block there if that
    /// is at hand. Ends the block; what is built after it is never run.
    fn go(&mut self, i: usize, to: Value) {
        self.forget();
        self.store(to, self.layout.ip);
        let none = self.fb.ins().iconst(I64, 2);
        self.fb
            .ins()
            .store(flags(), none, self.cpu, self.layout.link);
        self.look_up(i, to);
        let dead = self.fb.create_block();
        self.fb.switch_to_block(dead);
    }

    /// Push the address after the operation of `item`, a CALL, and go to
    /// `to`
    fn push_back(&mut self, item: &Item, i: usize, w: u32, to: Value) {
        let next = item.op.next as u32;
        let offset = self.stack_top(0u32.wrapping_sub(w));
        self.with_memory(item, i, SEG_SS as u8, offset, w, true, |t, at| {
            let ip = t.load(t.layout.ip);
            let next = t.constant(next);
            let back = t.fb.ins().iadd(ip, next);
            t.put(w, at, back);
            t.move_sp(0u32.wrapping_sub(w));
            t.go(i, to);
        });
    }

    /// The time of the run after this block, and whether that is inside the
    /// budget
    fn time(&mut self) -> (Value, Value) {
        let now = match self.head {
            Some((_, before)) => self.fb.ins().iadd_imm_s(before, i64::from(self.cycles)),
            None => {
                let before = self.load(self.layout.run_cycles);
                let extra = self.load(self.layout.extra_cycles);
                let now = self.fb.ins().iadd_imm_s(before, i64::from(self.cycles));
                self.fb.ins().iadd(now, extra)
            }
        };
        let budget = self.load(self.layout.budget);
        let early = self.fb.ins().icmp(IntCC::UnsignedLessThan, now, budget);
        (now, early)
    }

    /// `on`, and no code was changed
    fn unchanged(&mut self, on: Value) -> Value {
        let changed = self
            .fb
            .ins()
            .load(I8, flags(), self.cpu, self.layout.code_changed);
        let same = self.fb.ins().icmp_imm_u(IntCC::Equal, changed, 0);
        self.fb.ins().band(on, same)
    }

    /// End the block after a jump to `ip` that has no link: go on to the
    /// code of the block there, if the run loop would find that block
    /// without work (its page is in the page cache and the block is the
    /// latest one in its place of `Blocks::lookup`) and run it next.
    /// Otherwise return JUMP to the run loop, with everything as it would
    /// be without this.
    fn look_up(&mut self, i: usize, ip: Value) {
        let l = self.layout;
        let (now, early) = self.time();
        let on = self.unchanged(early);
        let (look, check, go, out) = (
            self.fb.create_block(),
            self.fb.create_block(),
            self.fb.create_block(),
            self.fb.create_block(),
        );
        // `Cpu8086::find_block`: the page of the address
        let base = self.load(l.seg + 4 * SEG_CS as i32);
        let linear = self.fb.ins().iadd(base, ip);
        let page = self.shift_right(linear, 12);
        let page = self.and(page, TLB_SIZE as u32 - 1);
        let page = self.fb.ins().uextend(I64, page);
        let user = self.fb.ins().load(I64, flags(), self.cpu, l.user);
        let page = self.fb.ins().bor(page, user);
        let page = self.fb.ins().imul_imm_s(page, size_of::<Page>() as i64);
        let pages = self.fb.ins().load(I64, flags(), self.cpu, l.pages);
        let page = self.fb.ins().iadd(pages, page);
        let known = self
            .fb
            .ins()
            .load(I32, flags(), page, offset_of!(Page, read) as i32);
        let wanted = self.and(linear, 0xFFFF_F000);
        let hit = self.fb.ins().icmp(IntCC::Equal, known, wanted);
        let on = self.fb.ins().band(on, hit);
        self.fb.ins().brif(on, look, &[], out, &[]);
        // `Blocks::find`: the latest block with a key like this one
        self.fb.switch_to_block(look);
        let add = self
            .fb
            .ins()
            .load(I32, flags(), page, offset_of!(Page, add) as i32);
        let offset = self.fb.ins().iadd(linear, add);
        let offset = self.fb.ins().uextend(I64, offset);
        let mode = self.fb.ins().load(I64, flags(), self.cpu, l.mode);
        let key = self.fb.ins().bor(offset, mode);
        let high = self.fb.ins().ushr_imm_u(key, 15);
        let slot = self.fb.ins().bxor(key, high);
        let slot = self.fb.ins().band_imm_u(slot, LOOKUP_SIZE as i64 - 1);
        let slot = self.fb.ins().ishl_imm_u(slot, 2);
        let lookup = self.fb.ins().load(I64, flags(), self.cpu, l.lookup);
        let slot = self.fb.ins().iadd(lookup, slot);
        let to = self.fb.ins().load(I32, flags(), slot, 0);
        let to = self.fb.ins().uextend(I64, to);
        let count = self.fb.ins().load(I64, flags(), self.cpu, l.block_count);
        let exists = self.fb.ins().icmp(IntCC::UnsignedLessThan, to, count);
        self.fb.ins().brif(exists, check, &[], out, &[]);
        // It is that block, has code, and ends inside the code segment
        self.fb.switch_to_block(check);
        let blocks = self.fb.ins().load(I64, flags(), self.cpu, l.block_base);
        let next = self.fb.ins().imul_imm_s(to, i64::from(l.block_size));
        let next = self.fb.ins().iadd(blocks, next);
        let is = self.fb.ins().load(I64, flags(), next, l.block_key);
        let valid = self.fb.ins().icmp(IntCC::Equal, is, key);
        let code = self.fb.ins().load(I64, flags(), next, l.block_native);
        let has_code = self.fb.ins().icmp_imm_u(IntCC::NotEqual, code, 0);
        let len = self.fb.ins().load(I32, flags(), next, l.block_len);
        let len = self.fb.ins().uextend(I64, len);
        let ip = self.fb.ins().uextend(I64, ip);
        let end = self.fb.ins().iadd(ip, len);
        let limit = self.fb.ins().load(I64, flags(), self.cpu, l.code_end);
        let inside = self
            .fb
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, end, limit);
        let ok = self.fb.ins().band(valid, has_code);
        let ok = self.fb.ins().band(ok, inside);
        self.fb.ins().brif(ok, go, &[], out, &[]);
        self.fb.switch_to_block(go);
        self.store(now, l.run_cycles);
        let zero = self.constant(0);
        self.store(zero, l.extra_cycles);
        self.fb
            .ins()
            .return_call_indirect(self.block, code, &[self.cpu]);
        self.fb.switch_to_block(out);
        self.leave(JUMP, i);
    }

    /// End the block with a jump to the code of the block that link `link`
    /// leads to, if the run loop would run that block next (`on` says what
    /// is known so far) and it has code. Otherwise return JUMP to the run
    /// loop, with everything as it would be without this.
    fn chain(&mut self, i: usize, link: usize, on: Value, now: Value, ip: Value) {
        let l = self.layout;
        let (look, go, out) = (
            self.fb.create_block(),
            self.fb.create_block(),
            self.fb.create_block(),
        );
        // The link: a block that exists
        let base = self.fb.ins().load(I64, flags(), self.cpu, l.block_base);
        let pair = l.block_links + (link * size_of::<Cell<(u32, u32)>>()) as i32;
        let from = self
            .fb
            .ins()
            .iadd_imm_s(base, i64::from(self.n) * i64::from(l.block_size));
        let to = self
            .fb
            .ins()
            .load(I32, flags(), from, pair + offset_of!((u32, u32), 0) as i32);
        let generation =
            self.fb
                .ins()
                .load(I32, flags(), from, pair + offset_of!((u32, u32), 1) as i32);
        let to = self.fb.ins().uextend(I64, to);
        let count = self.fb.ins().load(I64, flags(), self.cpu, l.block_count);
        let exists = self.fb.ins().icmp(IntCC::UnsignedLessThan, to, count);
        let on = self.fb.ins().band(on, exists);
        self.fb.ins().brif(on, look, &[], out, &[]);
        // That is still the one the link was made for, has code, and ends
        // inside the code segment
        self.fb.switch_to_block(look);
        let next = self.fb.ins().imul_imm_s(to, i64::from(l.block_size));
        let next = self.fb.ins().iadd(base, next);
        let is = self.fb.ins().load(I32, flags(), next, l.block_generation);
        let valid = self.fb.ins().icmp(IntCC::Equal, is, generation);
        let code = self.fb.ins().load(I64, flags(), next, l.block_native);
        let has_code = self.fb.ins().icmp_imm_u(IntCC::NotEqual, code, 0);
        let len = self.fb.ins().load(I32, flags(), next, l.block_len);
        let len = self.fb.ins().uextend(I64, len);
        let ip = self.fb.ins().uextend(I64, ip);
        let end = self.fb.ins().iadd(ip, len);
        let limit = self.fb.ins().load(I64, flags(), self.cpu, l.code_end);
        let inside = self
            .fb
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, end, limit);
        let ok = self.fb.ins().band(valid, has_code);
        let ok = self.fb.ins().band(ok, inside);
        self.fb.ins().brif(ok, go, &[], out, &[]);
        self.fb.switch_to_block(go);
        self.store(now, l.run_cycles);
        let zero = self.constant(0);
        self.store(zero, l.extra_cycles);
        self.fb
            .ins()
            .return_call_indirect(self.block, code, &[self.cpu]);
        self.fb.switch_to_block(out);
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

    fn give(&mut self, result: Value) {
        self.flush();
        if let Some((_, before)) = self.head {
            self.store(before, self.layout.run_cycles);
        }
        self.fb.ins().return_(&[result]);
    }
}
