//! Translation of a trace to Cranelift's IR: flow of control, scalar unit and
//! DMEM. The vector unit's instructions are in `vector.rs`.
//!
//! Every instruction does what the interpreter (`Rsp::execute`) does for it.
//! Registers live in host registers from their first use to the end of the
//! trace; wherever native code can end, it writes back those that have
//! changed. Time is only counted there and at accesses to COP0: the units an
//! issue takes are known when the trace is translated.

use super::super::block::{Block as RspBlock, End, Place};
use super::vector::Vectors;
use super::{at, cop0_signature, helper_signature, stub_signature, trace_signature};
use super::{cop0, halt, slot, Env, Exit, Follow, Helper, Link, Native, Part, TABLE_SIZE};
use crate::rsp::Rsp;
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::types::{I16, I32, I64, I8};
use cranelift_codegen::ir::{Block, InstBuilder, MemFlagsData, SigRef, Type, Value};
use cranelift_codegen::isa::TargetFrontendConfig;
use cranelift_frontend::FunctionBuilder;
use std::mem::offset_of;

fn rs(op: u32) -> usize {
    (op >> 21) as usize & 31
}
fn rt(op: u32) -> usize {
    (op >> 16) as usize & 31
}
fn rd(op: u32) -> usize {
    (op >> 11) as usize & 31
}
fn simm(op: u32) -> i32 {
    i32::from(op as i16)
}
fn uimm(op: u32) -> u32 {
    op & 0xFFFF
}

/// What a conditional branch asks (registers as operands).
#[derive(Clone, Copy)]
enum Test {
    Equal(usize, usize),
    NotEqual(usize, usize),
    NotPositive(usize),
    Positive(usize),
    Negative(usize),
    NotNegative(usize),
}

/// Where a branch goes.
#[derive(Clone, Copy)]
enum To {
    Fixed(u32),
    Register(usize),
}

#[derive(Clone, Copy)]
struct Branch {
    pc: u32,
    /// `None`: always taken.
    test: Option<Test>,
    /// Register for the return address.
    link: Option<usize>,
    to: To,
}

impl Branch {
    fn decode(op: u32, pc: u32) -> Option<Self> {
        let (s, t) = (rs(op), rt(op));
        let near = To::Fixed((pc + 4).wrapping_add_signed(simm(op) << 2) & 0xFFF);
        let far = To::Fixed(op << 2 & 0xFFF);
        let not_negative = (s != 0).then_some(Test::NotNegative(s));
        let (test, link, to) = match op >> 26 {
            0x00 if op & 0x3F == 0x08 => (None, None, To::Register(s)),
            0x00 if op & 0x3F == 0x09 => (None, Some(rd(op)), To::Register(s)),
            0x01 if t == 0x00 => (Some(Test::Negative(s)), None, near),
            0x01 if t == 0x01 => (not_negative, None, near),
            0x01 if t == 0x10 => (Some(Test::Negative(s)), Some(31), near),
            0x01 if t == 0x11 => (not_negative, Some(31), near),
            0x02 => (None, None, far),
            0x03 => (None, Some(31), far),
            0x04 => ((s != t).then_some(Test::Equal(s, t)), None, near),
            0x05 => (Some(Test::NotEqual(s, t)), None, near),
            0x06 => ((s != 0).then_some(Test::NotPositive(s)), None, near),
            0x07 => (Some(Test::Positive(s)), None, near),
            _ => return None,
        };
        Some(Self { pc, test, link, to })
    }

    /// The branch whose delay slot ends `block`, if it ends with one.
    fn at_end(block: &RspBlock) -> Option<Self> {
        if matches!(block.end, End::Plain(_)) {
            return None;
        }
        let issue = &block.issues[block.issues.len().checked_sub(2)?];
        if issue.dual {
            Self::decode(issue.op1, (issue.pc + 4) & 0xFFC)
        } else {
            Self::decode(issue.op0, issue.pc)
        }
    }
}

/// Target of the branch at the end of `block`, if it is always the same.
pub(super) fn target(block: &RspBlock) -> Option<u32> {
    match Branch::at_end(block)?.to {
        To::Fixed(pc) => Some(pc),
        To::Register(_) => None,
    }
}

/// MTC0 to SP_RD_LEN or SP_WR_LEN, or BREAK: native code ends here.
fn is_event(op: u32) -> bool {
    match op >> 26 {
        0x00 => op & 0x3F == 0x0D,
        0x10 => rs(op) == 4 && matches!(rd(op) & 15, 2 | 3),
        _ => false,
    }
}

/// How a trace goes on after `block`, which usually ends with a taken branch
/// or not.
pub(super) fn follow(block: &RspBlock, usually_taken: Option<bool>) -> Follow {
    let ends = |op: u32, runs: bool| runs && is_event(op);
    if block
        .issues
        .iter()
        .any(|i| ends(i.op0, true) || ends(i.op1, i.dual))
    {
        return Follow::Leave;
    }
    let Some(branch) = Branch::at_end(block) else {
        return Follow::Next;
    };
    match (branch.to, branch.test) {
        (To::Register(_), _) => Follow::Leave,
        (To::Fixed(_), None) => Follow::Target,
        (To::Fixed(target), Some(_)) => match usually_taken {
            Some(true) => Follow::Target,
            Some(false) => Follow::Next,
            // The end of a loop, most likely.
            None if target <= branch.pc => Follow::Leave,
            None => Follow::Next,
        },
    }
}

/// What is known about a register.
#[derive(Clone, Copy)]
enum Known {
    Const(u32),
    Value(Value),
}

/// The scalar unit's registers.
#[derive(Clone)]
struct Scalars {
    known: [Option<Known>; 32],
    /// Registers to be written back.
    changed: u32,
}

/// A branch whose delay slot is being translated.
#[derive(Clone, Copy)]
struct Pending {
    /// `None`: taken.
    taken: Option<Value>,
    to: Goal,
}

/// Target of a jump.
#[derive(Clone, Copy)]
enum Goal {
    Fixed(u32),
    /// 12 bits.
    Dynamic(Value),
}

/// Where native code goes on, or the RSP after native code: an address with a
/// pipeline state.
#[derive(Clone, Copy)]
enum Spot {
    Fixed(Place),
    /// 12 bits, and the numbers of the pipeline states if bit 2 is clear or
    /// set.
    Dynamic(Value, [u32; 2]),
}

/// An instruction of the current issue has started a DMA or halted the RSP.
#[derive(Clone, Copy)]
enum Event {
    No,
    /// If this is not zero.
    Maybe(Value),
    Sure,
}

/// A DMEM address.
#[derive(Clone, Copy)]
pub(super) enum Address {
    /// 12 bits.
    Fixed(u32),
    /// Only the lower 12 bits count.
    Dynamic(Value),
}

/// Bytes in the host's memory, if `good`.
#[derive(Clone, Copy)]
pub(super) struct Bytes {
    good: Good,
    base: Value,
    offset: i32,
}

#[derive(Clone, Copy)]
enum Good {
    Always,
    Never,
    If(Value),
}

/// Translate the trace `parts` into the function `fb` builds, whose signature
/// is [`trace_signature`].
pub(super) fn translate(
    fb: FunctionBuilder,
    env: &Env,
    parts: &[Part],
    config: TargetFrontendConfig,
) {
    let mut t = Translator::new(fb, env, parts[0].place);
    for part in parts {
        if !t.part(part) {
            break;
        }
    }
    t.fb.seal_all_blocks();
    t.fb.finalize(config);
}

pub(super) struct Translator<'a> {
    pub(super) fb: FunctionBuilder<'a>,
    pub(super) env: &'a Env,
    trace_sig: SigRef,
    pub(super) stub_sig: SigRef,
    pub(super) helper_sig: SigRef,
    cop0_sig: SigRef,
    /// The RSP, at [`super::BASE`].
    pub(super) rsp: Value,
    dmem: Value,
    /// Time left at the start of the trace.
    clock: Value,
    /// Units of the issues so far.
    spent: u32,
    scalars: Scalars,
    pub(super) vectors: Vectors,
    pending: Option<Pending>,
    event: Event,
}

/// Memory of the RSP's registers: always there and aligned.
pub(super) fn flags() -> MemFlagsData {
    MemFlagsData::trusted()
}

/// DMEM: always there.
pub(super) fn dmem_flags() -> MemFlagsData {
    MemFlagsData::new().with_notrap()
}

fn link(field: usize) -> i32 {
    at(offset_of!(Rsp, native) + offset_of!(Native, link) + field)
}

fn register(r: usize) -> i32 {
    at(offset_of!(Rsp, r) + 4 * r)
}

impl<'a> Translator<'a> {
    /// Start with the checks that the code is for `place`.
    fn new(mut fb: FunctionBuilder<'a>, env: &'a Env, place: Place) -> Self {
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        let params = fb.block_params(entry);
        let (rsp, clock, here) = (params[0], params[1], params[2]);
        let mut t = Self {
            trace_sig: fb.import_signature(trace_signature()),
            stub_sig: fb.import_signature(stub_signature()),
            helper_sig: fb.import_signature(helper_signature(env.host)),
            cop0_sig: fb.import_signature(cop0_signature(env.host)),
            fb,
            env,
            rsp,
            dmem: rsp,
            clock,
            spent: 0,
            scalars: Scalars {
                known: [None; 32],
                changed: 0,
            },
            vectors: Vectors::new(),
            pending: None,
            event: Event::No,
        };
        let expected = t.int(place.0);
        let other = t.fb.ins().icmp(IntCC::NotEqual, here, expected);
        t.aside(other, |t| {
            let word = t.fb.ins().band_imm_s(here, 0x3FF);
            let pc = t.fb.ins().ishl_imm_s(word, 2);
            t.leave(Exit::NoCode, clock, pc, here);
        });
        let dmem = at(offset_of!(Rsp, dmem));
        t.dmem = t.fb.ins().load(I64, flags(), rsp, dmem);
        t
    }

    pub(super) fn int(&mut self, v: u32) -> Value {
        self.fb.ins().iconst(I32, i64::from(v as i32))
    }

    /// Translate `rarely` in a block of its own for when `condition` holds,
    /// and go on if it does not. It has to leave the trace.
    fn aside(&mut self, condition: Value, rarely: impl FnOnce(&mut Self)) {
        let side = self.fb.create_block();
        let next = self.fb.create_block();
        self.fb.set_cold_block(side);
        self.fb.ins().brif(condition, side, &[], next, &[]);
        self.side(side, rarely);
        self.fb.switch_to_block(next);
    }

    /// Translate `way` in `block`, and forget what it did: it leaves the
    /// trace, which goes on without it.
    fn side(&mut self, block: Block, way: impl FnOnce(&mut Self)) {
        let scalars = self.scalars.clone();
        let vectors = self.vectors.save();
        let (spent, event) = (self.spent, self.event);
        self.fb.switch_to_block(block);
        way(self);
        self.scalars = scalars;
        self.vectors.restore(vectors);
        (self.spent, self.event) = (spent, event);
    }

    // ------------------------------------------------------------------
    // Flow of control

    /// Translate a block. Returns false when nothing can follow it.
    fn part(&mut self, part: &Part) -> bool {
        let issues = &part.block.issues;
        let (last, others) = issues.split_last().expect("a block has issues");
        // There has to be time for its last issue.
        let before_last = others.iter().map(|i| i.cost).sum::<u32>();
        let needed = i64::from(self.spent + before_last);
        let clock = self.clock;
        let short = self
            .fb
            .ins()
            .icmp_imm_s(IntCC::SignedLessThanOrEqual, clock, needed);
        self.aside(short, |t| {
            t.flush();
            t.leave_at(Exit::Short, Spot::Fixed(part.place));
        });

        for (issue, after) in others.iter().zip(&part.after) {
            self.issue(issue);
            if !self.check_event(issue.cost, Spot::Fixed(*after)) {
                return false;
            }
        }
        self.issue(last);
        self.end(part, last.cost)
    }

    fn issue(&mut self, issue: &super::Issue) {
        self.instruction(issue.op0, issue.pc);
        if issue.dual {
            self.instruction(issue.op1, (issue.pc + 4) & 0xFFC);
        }
        self.spent += issue.cost;
    }

    /// After the last issue of a block, which took `cost` units if there was
    /// no taken branch before it.
    fn end(&mut self, part: &Part, cost: u32) -> bool {
        let next = Spot::Fixed(Place::new(part.block.end_pc(), part.states[0]));
        let (Some(branch), End::DelaySlot { taken_extra, .. }) =
            (self.pending.take(), &part.block.end)
        else {
            return self.way(next, cost, part.follow == Follow::Next);
        };
        let target = match branch.to {
            Goal::Fixed(pc) => Spot::Fixed(part.target(pc)),
            Goal::Dynamic(pc) => Spot::Dynamic(pc, [part.states[1], part.states[2]]),
        };
        let extra = *taken_extra;
        let follow = part.follow;
        let taken_way = move |t: &mut Self| {
            t.spent += extra;
            t.way(target, cost + extra, follow == Follow::Target)
        };
        let Some(taken) = branch.taken else {
            return taken_way(self);
        };
        let (yes, no) = (self.fb.create_block(), self.fb.create_block());
        self.fb.ins().brif(taken, yes, &[], no, &[]);
        if follow == Follow::Target {
            self.side(no, |t| {
                t.way(next, cost, false);
            });
            self.fb.switch_to_block(yes);
            taken_way(self)
        } else {
            self.side(yes, |t| {
                taken_way(t);
            });
            self.fb.switch_to_block(no);
            self.way(next, cost, follow == Follow::Next)
        }
    }

    /// The RSP is at `spot`, after an issue of `cost` units. Go there, unless
    /// the trace goes `on` with it. Returns whether it does.
    fn way(&mut self, spot: Spot, cost: u32, on: bool) -> bool {
        if !self.check_event(cost, spot) {
            return false;
        }
        if !on {
            self.flush();
            self.go(spot);
        }
        on
    }

    /// End native code if there was an event in the issue before `spot`.
    /// Returns false if there was one for sure.
    fn check_event(&mut self, cost: u32, spot: Spot) -> bool {
        let stop = move |t: &mut Self| {
            t.flush();
            let charge = t.int(cost);
            let to = link(offset_of!(Link, charge));
            t.fb.ins().store(flags(), charge, t.rsp, to);
            t.leave_at(Exit::Event, spot);
        };
        match std::mem::replace(&mut self.event, Event::No) {
            Event::No => {}
            Event::Maybe(event) => self.aside(event, stop),
            Event::Sure => {
                stop(self);
                return false;
            }
        }
        true
    }

    /// Time left after the issues so far.
    fn clock_now(&mut self) -> Value {
        let spent = i64::from(self.spent);
        self.fb.ins().iadd_imm_s(self.clock, -spent)
    }

    /// Number of the place a spot is, and its address.
    fn number(&mut self, spot: Spot) -> (Value, Value) {
        match spot {
            Spot::Fixed(place) => (self.int(place.0), self.int(place.pc())),
            Spot::Dynamic(pc, states) => {
                let word = self.fb.ins().ushr_imm_s(pc, 2);
                let [even, odd] = states.map(|s| self.int(s << Place::STATE_SHIFT));
                let bit = self.fb.ins().band_imm_s(pc, 4);
                let state = self.fb.ins().select(bit, odd, even);
                (self.fb.ins().bor(word, state), pc)
            }
        }
    }

    /// Jump to the code for `spot`.
    fn go(&mut self, spot: Spot) {
        let (place, pc) = self.number(spot);
        let clock = self.clock_now();
        let table = self.fb.ins().iconst(I64, self.env.table as i64);
        let (entry, offset) = match spot {
            Spot::Fixed(place) => (table, 8 * slot(place.0) as i32),
            Spot::Dynamic(..) => {
                // Code is only for addresses of instructions.
                let odd = self.fb.ins().band_imm_s(pc, 3);
                self.aside(odd, |t| t.leave(Exit::NoCode, clock, pc, place));
                let index = self.fb.ins().band_imm_s(place, TABLE_SIZE as i64 - 1);
                let index = self.fb.ins().uextend(I64, index);
                let offset = self.fb.ins().ishl_imm_s(index, 3);
                (self.fb.ins().iadd(table, offset), 0)
            }
        };
        let code = self.fb.ins().load(I64, flags(), entry, offset);
        let args = [self.rsp, clock, place];
        self.fb
            .ins()
            .return_call_indirect(self.trace_sig, code, &args);
    }

    fn leave_at(&mut self, exit: Exit, spot: Spot) {
        let (place, pc) = self.number(spot);
        let clock = self.clock_now();
        self.leave(exit, clock, pc, place);
    }

    /// End native code. Registers must have been written back.
    fn leave(&mut self, exit: Exit, clock: Value, pc: Value, place: Value) {
        let exit = self.fb.ins().iconst(I8, exit as i64);
        for (value, field) in [
            (pc, offset_of!(Link, pc)),
            (place, offset_of!(Link, place)),
            (exit, offset_of!(Link, exit)),
        ] {
            self.fb.ins().store(flags(), value, self.rsp, link(field));
        }
        self.fb.ins().return_(&[clock]);
    }

    /// Write back all registers that have changed.
    fn flush(&mut self) {
        for r in 1..32 {
            if self.scalars.changed >> r & 1 != 0 {
                let v = self.get(r);
                self.fb.ins().store(flags(), v, self.rsp, register(r));
            }
        }
        self.flush_vectors();
    }

    // ------------------------------------------------------------------
    // Scalar unit

    pub(super) fn get(&mut self, r: usize) -> Value {
        if r == 0 {
            return self.int(0);
        }
        match self.scalars.known[r] {
            Some(Known::Value(v)) => v,
            Some(Known::Const(c)) => self.int(c),
            None => {
                let v = self.fb.ins().load(I32, flags(), self.rsp, register(r));
                self.scalars.known[r] = Some(Known::Value(v));
                v
            }
        }
    }

    fn constant(&self, r: usize) -> Option<u32> {
        match self.scalars.known[r] {
            _ if r == 0 => Some(0),
            Some(Known::Const(c)) => Some(c),
            _ => None,
        }
    }

    fn put(&mut self, r: usize, known: Known) {
        if r != 0 {
            self.scalars.known[r] = Some(known);
            self.scalars.changed |= 1 << r;
        }
    }

    pub(super) fn set(&mut self, r: usize, v: Value) {
        self.put(r, Known::Value(v));
    }

    fn call(&mut self, sig: SigRef, helper: usize, args: &[Value]) -> Value {
        let f = self.fb.ins().iconst(I64, helper as i64);
        let call = self.fb.ins().call_indirect(sig, f, args);
        self.fb.inst_results(call)[0]
    }

    /// Call a helper in the usual way.
    pub(super) fn call_helper(&mut self, helper: Helper, op: u32, a: Value) -> Value {
        let (op, zero) = (self.int(op), self.int(0));
        let args = [self.rsp, op, a, zero];
        self.call(self.helper_sig, helper as usize, &args)
    }

    /// Call a helper that keeps all registers.
    pub(super) fn call_stub(&mut self, stub: usize, op: u32, a: Value, b: Value) {
        let op = self.int(op);
        let f = self.fb.ins().iconst(I64, stub as i64);
        let args = [self.rsp, op, a, b];
        self.fb.ins().call_indirect(self.stub_sig, f, &args);
    }

    /// Result of [`Self::call_stub`].
    fn stub_value(&mut self) -> Value {
        let at = link(offset_of!(Link, value));
        self.fb.ins().load(I32, flags(), self.rsp, at)
    }

    fn instruction(&mut self, op: u32, pc: u32) {
        if let Some(branch) = Branch::decode(op, pc) {
            return self.branch(branch);
        }
        match op >> 26 {
            0x00 if op & 0x3F == 0x0D => {
                let zero = self.int(0);
                self.call_helper(halt, op, zero);
                self.event = Event::Sure;
            }
            0x00 => self.special(op),
            0x08..=0x0F => self.immediate(op),
            0x10 => self.cop0(op),
            0x12 if op >> 25 & 1 != 0 => self.vector(op),
            0x12 => self.vector_move(op),
            0x20 | 0x21 | 0x23..=0x25 | 0x27 => self.load(op),
            0x28 | 0x29 | 0x2B => self.store(op),
            0x32 => self.vector_load(op),
            0x3A => self.vector_store(op),
            _ => {} // invalid opcodes are ignored
        }
    }

    fn branch(&mut self, branch: Branch) {
        let taken = branch.test.map(|test| {
            let (cc, s, t) = match test {
                Test::Equal(s, t) => (IntCC::Equal, s, t),
                Test::NotEqual(s, t) => (IntCC::NotEqual, s, t),
                Test::NotPositive(s) => (IntCC::SignedLessThanOrEqual, s, 0),
                Test::Positive(s) => (IntCC::SignedGreaterThan, s, 0),
                Test::Negative(s) => (IntCC::SignedLessThan, s, 0),
                Test::NotNegative(s) => (IntCC::SignedGreaterThanOrEqual, s, 0),
            };
            let (s, t) = (self.get(s), self.get(t));
            self.fb.ins().icmp(cc, s, t)
        });
        let to = match branch.to {
            To::Fixed(pc) => Goal::Fixed(pc),
            To::Register(r) => match self.constant(r) {
                Some(pc) if pc & 3 == 0 => Goal::Fixed(pc & 0xFFF),
                _ => {
                    let pc = self.get(r);
                    Goal::Dynamic(self.fb.ins().band_imm_s(pc, 0xFFF))
                }
            },
        };
        if let Some(r) = branch.link {
            self.put(r, Known::Const((branch.pc + 8) & 0xFFF));
        }
        self.pending = Some(Pending { taken, to });
    }

    fn special(&mut self, op: u32) {
        if rd(op) == 0 {
            return;
        }
        let (r, sa) = (rd(op), i64::from(op >> 6 & 31));
        if op & 0x3F == 0 && sa == 0 || matches!(op & 0x3F, 0x20 | 0x21 | 0x25) && rs(op) == 0 {
            // A move from register `rt`.
            if let Some(c) = self.constant(rt(op)) {
                return self.put(r, Known::Const(c));
            }
            let t = self.get(rt(op));
            return self.set(r, t);
        }
        if let (0x00, Some(t)) = (op & 0x3F, self.constant(rt(op))) {
            return self.put(r, Known::Const(t << sa));
        }
        let (s, t) = (self.get(rs(op)), self.get(rt(op)));
        let ins = self.fb.ins();
        let v = match op & 0x3F {
            0x00 => ins.ishl_imm_s(t, sa),
            0x02 => ins.ushr_imm_s(t, sa),
            0x03 => ins.sshr_imm_s(t, sa),
            0x04 => ins.ishl(t, s),
            0x06 => ins.ushr(t, s),
            0x07 => ins.sshr(t, s),
            0x20 | 0x21 => ins.iadd(s, t),
            0x22 | 0x23 => ins.isub(s, t),
            0x24 => ins.band(s, t),
            0x25 => ins.bor(s, t),
            0x26 => ins.bxor(s, t),
            0x27 => {
                let v = ins.bor(s, t);
                self.fb.ins().bnot(v)
            }
            0x2A => self.compare(IntCC::SignedLessThan, s, t),
            0x2B => self.compare(IntCC::UnsignedLessThan, s, t),
            // Invalid SPECIAL opcodes behave like SRLV rd, rs, rs.
            _ => ins.ushr(s, s),
        };
        self.set(r, v);
    }

    fn compare(&mut self, cc: IntCC, a: Value, b: Value) -> Value {
        let less = self.fb.ins().icmp(cc, a, b);
        self.fb.ins().uextend(I32, less)
    }

    fn immediate(&mut self, op: u32) {
        let (r, signed, unsigned) = (rt(op), simm(op), uimm(op));
        if let Some(s) = self.constant(rs(op)) {
            let c = match op >> 26 {
                0x08 | 0x09 => s.wrapping_add_signed(signed),
                0x0A => u32::from((s as i32) < signed),
                0x0B => u32::from(s < signed as u32),
                0x0C => s & unsigned,
                0x0D => s | unsigned,
                0x0E => s ^ unsigned,
                _ => unsigned << 16,
            };
            return self.put(r, Known::Const(c));
        }
        let s = self.get(rs(op));
        let v = match op >> 26 {
            0x08 | 0x09 => self.fb.ins().iadd_imm_s(s, i64::from(signed)),
            0x0A | 0x0B => {
                let i = self.int(signed as u32);
                let cc = if op >> 26 == 0x0A {
                    IntCC::SignedLessThan
                } else {
                    IntCC::UnsignedLessThan
                };
                self.compare(cc, s, i)
            }
            0x0C => self.fb.ins().band_imm_s(s, i64::from(unsigned)),
            0x0D => self.fb.ins().bor_imm_s(s, i64::from(unsigned)),
            0x0E => self.fb.ins().bxor_imm_s(s, i64::from(unsigned)),
            _ => return self.put(r, Known::Const(unsigned << 16)),
        };
        self.set(r, v);
    }

    fn cop0(&mut self, op: u32) {
        let write = match rs(op) {
            0 => false,
            4 => true,
            _ => return,
        };
        let r = rd(op) as u32 & 15;
        // SP_DMA_FULL and SP_DMA_BUSY: there is no DMA in native code.
        if !write && matches!(r, 5 | 6) {
            return self.put(rt(op), Known::Const(0));
        }
        let value = if write { self.get(rt(op)) } else { self.int(0) };
        let r = self.int(if write { 16 + r } else { r });
        let clock = self.clock_now();
        let args = [self.rsp, r, value, clock];
        let result = self.call(self.cop0_sig, cop0 as *const () as usize, &args);
        match (write, rd(op) & 15) {
            (false, _) => self.set(rt(op), result),
            (true, 2 | 3) => self.event = Event::Sure,
            (true, 4) => self.event = Event::Maybe(result),
            (true, _) => {}
        }
    }

    // ------------------------------------------------------------------
    // DMEM

    /// The sum of a register and an offset.
    pub(super) fn address(&mut self, base: usize, offset: i32) -> Address {
        if let Some(c) = self.constant(base) {
            return Address::Fixed(c.wrapping_add_signed(offset) & 0xFFF);
        }
        let base = self.get(base);
        Address::Dynamic(if offset == 0 {
            base
        } else {
            self.fb.ins().iadd_imm_s(base, i64::from(offset))
        })
    }

    /// `size` bytes at `address`; good if they are in one piece, or, if
    /// `aligned`, at a multiple of their size.
    pub(super) fn bytes(&mut self, address: Address, size: u32, aligned: bool) -> Bytes {
        let a = match address {
            Address::Fixed(a) => {
                let good = if aligned {
                    a % size == 0
                } else {
                    a + size <= 4096
                };
                return Bytes {
                    good: if good { Good::Always } else { Good::Never },
                    base: self.dmem,
                    offset: a as i32,
                };
            }
            Address::Dynamic(a) => self.fb.ins().band_imm_s(a, 0xFFF),
        };
        let good = if size == 1 {
            Good::Always
        } else if aligned {
            let odd = self.fb.ins().band_imm_s(a, i64::from(size) - 1);
            Good::If(self.fb.ins().icmp_imm_s(IntCC::Equal, odd, 0))
        } else {
            let last = i64::from(4096 - size);
            let cc = IntCC::UnsignedLessThanOrEqual;
            Good::If(self.fb.ins().icmp_imm_s(cc, a, last))
        };
        let a = self.fb.ins().uextend(I64, a);
        Bytes {
            good,
            base: self.fb.ins().iadd(self.dmem, a),
            offset: 0,
        }
    }

    /// Access `bytes` with `plain` if they are good, else with `rarely`,
    /// which must not find out anything about registers. Both have the same
    /// type of result, or none.
    pub(super) fn access(
        &mut self,
        bytes: Bytes,
        result: Option<Type>,
        plain: impl FnOnce(&mut Self, Value, i32) -> Option<Value>,
        rarely: impl FnOnce(&mut Self) -> Option<Value>,
    ) -> Option<Value> {
        let good = match bytes.good {
            Good::Always => return plain(self, bytes.base, bytes.offset),
            Good::Never => return rarely(self),
            Good::If(good) => good,
        };
        let (yes, no, next) = (
            self.fb.create_block(),
            self.fb.create_block(),
            self.fb.create_block(),
        );
        self.fb.set_cold_block(no);
        if let Some(ty) = result {
            self.fb.append_block_param(next, ty);
        }
        self.fb.ins().brif(good, yes, &[], no, &[]);
        self.fb.switch_to_block(yes);
        let v = plain(self, bytes.base, bytes.offset);
        self.fb
            .ins()
            .jump(next, &v.map(Into::into).into_iter().collect::<Vec<_>>());
        self.fb.switch_to_block(no);
        let v = rarely(self);
        self.fb
            .ins()
            .jump(next, &v.map(Into::into).into_iter().collect::<Vec<_>>());
        self.fb.switch_to_block(next);
        self.fb.block_params(next).first().copied()
    }

    /// The address as a number.
    pub(super) fn address_value(&mut self, address: Address) -> Value {
        match address {
            Address::Fixed(a) => self.int(a),
            Address::Dynamic(a) => a,
        }
    }

    fn load(&mut self, op: u32) {
        if rt(op) == 0 {
            return;
        }
        let (ty, signed) = match op >> 26 {
            0x20 => (I8, true),
            0x24 => (I8, false),
            0x21 => (I16, true),
            0x25 => (I16, false),
            _ => (I32, false),
        };
        let address = self.address(rs(op), simm(op));
        let bytes = self.bytes(address, ty.bytes(), false);
        let v = self.access(
            bytes,
            Some(I32),
            |t, base, offset| {
                let mut v = t.fb.ins().load(ty, dmem_flags(), base, offset);
                if ty != I8 {
                    v = t.fb.ins().bswap(v);
                }
                Some(match (ty == I32, signed) {
                    (true, _) => v,
                    (_, true) => t.fb.ins().sextend(I32, v),
                    (_, false) => t.fb.ins().uextend(I32, v),
                })
            },
            |t| {
                let (a, zero) = (t.address_value(address), t.int(0));
                t.call_stub(t.env.stubs.load, op, a, zero);
                Some(t.stub_value())
            },
        );
        if let Some(v) = v {
            self.set(rt(op), v);
        }
    }

    fn store(&mut self, op: u32) {
        let ty = match op >> 26 {
            0x28 => I8,
            0x29 => I16,
            _ => I32,
        };
        let value = self.get(rt(op));
        let address = self.address(rs(op), simm(op));
        let bytes = self.bytes(address, ty.bytes(), false);
        self.access(
            bytes,
            None,
            |t, base, offset| {
                let mut v = value;
                if ty != I32 {
                    v = t.fb.ins().ireduce(ty, v);
                }
                if ty != I8 {
                    v = t.fb.ins().bswap(v);
                }
                t.fb.ins().store(dmem_flags(), v, base, offset);
                None
            },
            |t| {
                let a = t.address_value(address);
                t.call_stub(t.env.stubs.store, op, a, value);
                None
            },
        );
    }
}
