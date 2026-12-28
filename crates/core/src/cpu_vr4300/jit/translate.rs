//! Translation of a region of MIPS instructions to Cranelift's IR.
//!
//! Every instruction does what the interpreter (`exec.rs`, `fpu.rs`) does
//! for it. What native code keeps in host registers:
//!
//! - The cycles left until the run has to stop. A segment (instructions that
//!   run in a row, within one cache line) takes its cycles off them at its
//!   start, if there is time for all of it; whoever leaves a segment early
//!   gives back the rest.
//! - Values of the CPU's registers, for as long as it is clear what a
//!   register holds: from one label or call to the next. Results are always
//!   written to the `Vr4300` as well, so there is nothing to save when a
//!   region is left.
//!
//! The program counter and the pipeline state are only stored where a region
//! is left.

use super::{region_signature, signature, stub_signature};
use super::{slot, Call, Env, Exit, Memory, Region, MAX_WORDS, STOP_LIMIT, TABLE_MASK};
use crate::cpu_vr4300::block::{itlb_entry, itlb_index};
use crate::cpu_vr4300::cache::ICache;
use crate::cpu_vr4300::fpu::Quick;
use crate::cpu_vr4300::FpuMode;
use cranelift_codegen::ir::condcodes::{CondCode, IntCC};
use cranelift_codegen::ir::types::{I16, I32, I64, I8};
use cranelift_codegen::ir::{Block, InstBuilder, MemFlagsData, SigRef, Type, Value};
use cranelift_codegen::isa::TargetFrontendConfig;
use cranelift_frontend::FunctionBuilder;

fn rs(w: u32) -> usize {
    (w >> 21) as usize & 31
}
fn rt(w: u32) -> usize {
    (w >> 16) as usize & 31
}
fn rd(w: u32) -> usize {
    (w >> 11) as usize & 31
}
fn sa(w: u32) -> usize {
    (w >> 6) as usize & 31
}
fn simm(w: u32) -> i64 {
    i64::from(w as i16)
}
fn uimm(w: u32) -> i64 {
    i64::from(w & 0xFFFF)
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
    /// The FPU's condition flag has this value.
    Fpu(bool),
}

/// Where a branch goes.
#[derive(Clone, Copy)]
enum To {
    /// Bytes from the delay slot.
    Near(i64),
    /// Within 256 MB.
    Far(u32),
    Register(usize),
}

#[derive(Clone, Copy)]
struct Branch {
    /// `None`: always taken.
    test: Option<Test>,
    /// The delay slot only runs if the branch is taken.
    likely: bool,
    /// Register for the return address.
    link: Option<usize>,
    to: To,
}

impl Branch {
    fn decode(w: u32, mode: FpuMode) -> Option<Self> {
        let (s, t) = (rs(w), rt(w));
        let near = To::Near(simm(w) << 2);
        let (test, likely, link, to) = match w >> 26 {
            0x00 if w & 0x3F == 0x08 => (None, false, None, To::Register(s)),
            0x00 if w & 0x3F == 0x09 => (None, false, Some(rd(w)), To::Register(s)),
            0x01 if matches!(t, 0x00..=0x03 | 0x10..=0x13) => {
                let test = match (t & 1, s) {
                    (0, _) => Some(Test::Negative(s)),
                    (_, 0) => None,
                    _ => Some(Test::NotNegative(s)),
                };
                (test, t & 2 != 0, (t & 0x10 != 0).then_some(31), near)
            }
            0x02 => (None, false, None, To::Far(w & 0x03FF_FFFF)),
            0x03 => (None, false, Some(31), To::Far(w & 0x03FF_FFFF)),
            op @ (0x04..=0x07 | 0x14..=0x17) => {
                let test = match op & 3 {
                    0 if s == t => None,
                    0 => Some(Test::Equal(s, t)),
                    1 => Some(Test::NotEqual(s, t)),
                    2 if s == 0 => None,
                    2 => Some(Test::NotPositive(s)),
                    _ => Some(Test::Positive(s)),
                };
                (test, op & 0x10 != 0, None, near)
            }
            0x11 if s == 0x08 && t < 4 && mode != FpuMode::Off => {
                (Some(Test::Fpu(t & 1 != 0)), t & 2 != 0, None, near)
            }
            _ => return None,
        };
        Some(Self {
            test,
            likely,
            link,
            to,
        })
    }
}

/// How the translation deals with an instruction.
#[derive(Clone, Copy)]
enum Class {
    /// The next one follows, after this many cycles (or more, if a helper
    /// finds out so).
    Plain(u32),
    /// A branch with a plain instruction in its delay slot.
    Branch(Branch),
    /// Left to the interpreter: it can change the mode, the instruction
    /// cache or the address translation, or always raises an exception.
    Leave,
    /// Not part of this region: a branch whose delay slot is out of reach.
    End,
}

fn classify(w: u32, mode: FpuMode) -> Class {
    if let Some(b) = Branch::decode(w, mode) {
        return Class::Branch(b);
    }
    let fpu = mode != FpuMode::Off;
    Class::Plain(match w >> 26 {
        0x00 => match w & 0x3F {
            0x18 | 0x19 => 5,
            0x1A | 0x1B => 37,
            0x1C | 0x1D => 8,
            0x1E | 0x1F => 69,
            0x00 | 0x02..=0x04 | 0x06 | 0x07 | 0x0F..=0x14 | 0x16 | 0x17 => 1,
            0x20..=0x27 | 0x2A..=0x34 | 0x36 | 0x38 | 0x3A..=0x3C | 0x3E | 0x3F => 1,
            _ => return Class::Leave,
        },
        // Traps
        0x01 if matches!(rt(w), 0x08..=0x0C | 0x0E) => 1,
        0x08..=0x0F | 0x18..=0x1B | 0x20..=0x2E => 1,
        // MFC0, and MTC0 to Status
        0x10 if rs(w) == 0 || is_mtc0_status(w) => 1,
        // CACHE: only the data cache's operations.
        0x2F if rt(w) & 3 == 1 => 1,
        0x30 | 0x34 | 0x37 | 0x38 | 0x3C | 0x3F => 1,
        0x31 | 0x35 | 0x39 | 0x3D if fpu => 1,
        0x11 if fpu => match rs(w) {
            0x00..=0x02 | 0x04..=0x06 => 1,
            0x11 if matches!(w & 0x3F, 0x03 | 0x04) => 58,
            0x10 | 0x11 | 0x14 | 0x15 => 1 + Quick::of(w).map_or(0, |(_, stall)| stall),
            _ => return Class::Leave,
        },
        _ => return Class::Leave,
    })
}

fn is_mtc0_status(w: u32) -> bool {
    rs(w) == 4 && rd(w) == STATUS
}

/// The instruction depends on [`FpuMode`].
fn is_fpu(w: u32) -> bool {
    matches!(w >> 26, 0x11 | 0x31 | 0x35 | 0x39 | 0x3D)
}

/// What a region consists of.
pub(super) struct Plan {
    base: u64,
    class: Vec<Class>,
    /// One bit per instruction: jumped to from within the region.
    labels: u64,
    uses_fpu: bool,
}

const _: () = assert!(MAX_WORDS <= 64);

impl Plan {
    /// Find out what can be reached from the first instruction without
    /// leaving the region.
    pub(super) fn new(region: &Region) -> Self {
        let words = &region.words;
        let mut class: Vec<Class> = words.iter().map(|w| classify(*w, region.mode)).collect();
        for i in 0..class.len() {
            if matches!(class[i], Class::Branch(_)) {
                match class.get(i + 1) {
                    Some(Class::Plain(_)) => {}
                    // The next region starts with it, unless it does so here.
                    None if i != 0 => class[i] = Class::End,
                    _ => class[i] = Class::Leave,
                }
            }
        }
        let mut plan = Self {
            base: region.pc as i32 as u64,
            class,
            labels: 0,
            uses_fpu: false,
        };
        let mut reached = 0u64;
        let mut starts = vec![0];
        while let Some(mut i) = starts.pop() {
            while i < words.len() && reached >> i & 1 == 0 {
                reached |= 1 << i;
                plan.uses_fpu |= is_fpu(words[i]);
                match plan.class[i] {
                    Class::Plain(_) => i += 1,
                    Class::Leave | Class::End => break,
                    Class::Branch(b) => {
                        plan.uses_fpu |= is_fpu(words[i + 1]);
                        if let Some(target) = plan.target(i, b.to) {
                            if let Some(t) = plan.index(target) {
                                plan.labels |= 1 << t;
                                starts.push(t);
                            }
                        }
                        if b.test.is_none() {
                            break;
                        }
                        i += 2;
                    }
                }
            }
        }
        plan
    }

    pub(super) fn uses_fpu(&self) -> bool {
        self.uses_fpu
    }

    /// There is nothing to translate.
    pub(super) fn is_empty(&self) -> bool {
        matches!(self.class[0], Class::Leave)
    }

    /// Address of instruction `i`.
    fn pc(&self, i: usize) -> u64 {
        self.base.wrapping_add(4 * i as u64)
    }

    /// Target of a branch at `i`, if it is always the same.
    fn target(&self, i: usize, to: To) -> Option<u64> {
        let delay_slot = self.pc(i + 1);
        match to {
            To::Near(offset) => Some(delay_slot.wrapping_add(offset as u64)),
            To::Far(words) => Some(delay_slot & !0x0FFF_FFFF | u64::from(words) << 2),
            To::Register(_) => None,
        }
    }

    /// Instruction at `pc`, if the region can go on there. Delay slots only
    /// come with their branch.
    fn index(&self, pc: u64) -> Option<usize> {
        let i = usize::try_from(pc.wrapping_sub(self.base) / 4).ok()?;
        let delay_slot = i > 0 && matches!(self.class.get(i - 1), Some(Class::Branch(_)));
        let inside = !matches!(self.class.get(i)?, Class::End);
        (inside && !delay_slot).then_some(i)
    }

    fn is_label(&self, i: usize) -> bool {
        self.labels >> i & 1 != 0
    }

    /// Instruction `i` is the first one of a cache line.
    fn starts_line(&self, i: usize) -> bool {
        self.pc(i) & 31 == 0
    }
}

/// Number of the COP0 register Status.
const STATUS: usize = 12;

/// What is known about the contents of a register.
#[derive(Clone, Copy)]
enum Known {
    Const(u64),
    Value(Value),
    /// The last one is the result of comparing the others.
    Compare(IntCC, Value, Value, Value),
}

/// Register numbers after the general purpose ones.
const HI: usize = 32;
const LO: usize = 33;
type Registers = [Option<Known>; 34];

/// Target of a jump.
#[derive(Clone, Copy)]
enum Goal {
    Static(u64),
    Dynamic(Value),
}

/// The branch whose delay slot is being translated.
#[derive(Clone, Copy)]
struct Pending {
    /// Instruction in the delay slot.
    slot: usize,
    /// Whether it is taken; if not, the code goes on after the delay slot.
    /// `None`: it is.
    taken: Option<Value>,
    to: Goal,
}

/// A load or store.
#[derive(Clone, Copy)]
struct Access {
    ty: Type,
    store: bool,
    signed: bool,
    fpu: bool,
}

impl Access {
    /// Those that native code does itself on a data cache hit.
    fn decode(w: u32) -> Option<Self> {
        let (ty, store, signed, fpu) = match w >> 26 {
            0x20 => (I8, false, true, false),
            0x21 => (I16, false, true, false),
            0x23 => (I32, false, true, false),
            0x24 => (I8, false, false, false),
            0x25 => (I16, false, false, false),
            0x27 => (I32, false, false, false),
            0x37 => (I64, false, false, false),
            0x28 => (I8, true, false, false),
            0x29 => (I16, true, false, false),
            0x2B => (I32, true, false, false),
            0x3F => (I64, true, false, false),
            0x31 => (I32, false, false, true),
            0x35 => (I64, false, false, true),
            0x39 => (I32, true, false, true),
            0x3D => (I64, true, false, true),
            _ => return None,
        };
        Some(Self {
            ty,
            store,
            signed,
            fpu,
        })
    }
}

/// Translate `region` into the function `fb` builds, whose signature is
/// [`region_signature`].
pub(super) fn translate(
    fb: FunctionBuilder,
    env: &Env,
    region: &Region,
    plan: Plan,
    config: TargetFrontendConfig,
) {
    let mut t = Translator::new(fb, env, region, plan);
    t.walk();
    t.end();
    t.fb.seal_all_blocks();
    t.fb.finalize(config);
}

struct Translator<'a> {
    fb: FunctionBuilder<'a>,
    env: &'a Env,
    region: &'a Region,
    plan: Plan,
    region_sig: SigRef,
    stub_sig: SigRef,
    helper_sig: SigRef,
    cpu: Value,
    /// Cycles left at the end of the current segment.
    left: Value,
    /// Cycles of the instructions still to come in the segment.
    rest: u32,
    regs: Registers,
    pending: Option<Pending>,
    /// Nobody has looked at the cache line of the next instruction.
    new_line: bool,
    labels: [Option<Block>; MAX_WORDS],
    /// Leaves native code: parameters are the cycles left, the next
    /// instruction's address and an [`Exit`].
    leave: Block,
    /// Leaves native code after a helper has stored the state (parameter:
    /// what it returned).
    stopped: Block,
}

impl<'a> Translator<'a> {
    fn new(mut fb: FunctionBuilder<'a>, env: &'a Env, region: &'a Region, plan: Plan) -> Self {
        let entry = fb.create_block();
        fb.append_block_params_for_function_params(entry);
        fb.switch_to_block(entry);
        let params = fb.block_params(entry);
        let (cpu, left, pc) = (params[0], params[1], params[2]);
        let host = env.host;
        let region_sig = fb.import_signature(region_signature());
        let stub_sig = fb.import_signature(stub_signature());
        let helper_sig = fb.import_signature(signature(host, 4));
        let mut t = Self {
            leave: cold_block(&mut fb, 3),
            stopped: cold_block(&mut fb, 1),
            fb,
            env,
            region,
            plan,
            region_sig,
            stub_sig,
            helper_sig,
            cpu,
            left,
            rest: 0,
            regs: [None; 34],
            pending: None,
            new_line: true,
            labels: [None; MAX_WORDS],
        };
        t.check_entry(pc);
        t
    }

    /// The code is for one address, address translation and [`FpuMode`].
    fn check_entry(&mut self, pc: Value) {
        let other = cold_block(&mut self.fb, 0);
        let here = self
            .fb
            .ins()
            .icmp_imm_s(IntCC::Equal, pc, self.plan.base as i64);
        self.go_on_if(here, other);
        if let Some(paddr) = self.region.paddr {
            let at = self.env.off.itlb + 8 * itlb_index(self.region.pc) as i32;
            let page = self.fb.ins().load(I64, flags(), self.cpu, at);
            let expected = itlb_entry(self.region.pc, paddr);
            let same = self
                .fb
                .ins()
                .icmp_imm_s(IntCC::Equal, page, expected as i64);
            self.go_on_if(same, other);
        }
        if self.plan.uses_fpu {
            let at = self.env.off.fpu_mode;
            let mode = self.fb.ins().load(I8, flags(), self.cpu, at);
            let same = self
                .fb
                .ins()
                .icmp_imm_s(IntCC::Equal, mode, self.region.mode as i64);
            self.go_on_if(same, other);
        }
        let start = self.fb.create_block();
        self.fb.ins().jump(start, &[]);
        self.fb.switch_to_block(other);
        self.leave_for(self.left, pc, Exit::NoCode);
        self.fb.switch_to_block(start);
    }

    /// Continue in a new block if `condition` holds, else at `other`.
    fn go_on_if(&mut self, condition: Value, other: Block) {
        let next = self.fb.create_block();
        self.fb.ins().brif(condition, next, &[], other, &[]);
        self.fb.switch_to_block(next);
    }

    /// Translate all that can be reached, in the order of addresses.
    fn walk(&mut self) {
        let n = self.region.words.len();
        // The current block goes on with the next instruction.
        let mut open = true;
        let mut i = 0;
        while i < n {
            if self.plan.is_label(i) {
                let label = self.label(i);
                if open {
                    self.fb.ins().jump(label, &[self.left.into()]);
                }
                self.fb.switch_to_block(label);
                self.left = self.fb.block_params(label)[0];
                self.regs = [None; 34];
                self.new_line = true;
                open = true;
            }
            if !open {
                i += 1;
                continue;
            }
            if self.new_line || self.plan.starts_line(i) {
                self.start_segment(i);
            }
            match self.plan.class[i] {
                Class::Plain(cost) => {
                    self.plain(i, cost);
                    i += 1;
                }
                Class::Branch(b) => {
                    open = self.branch(i, b);
                    i += 2;
                }
                Class::Leave => {
                    self.leave_at(i, self.left);
                    open = false;
                    i += 1;
                }
                Class::End => {
                    self.go(self.left, Goal::Static(self.plan.pc(i)));
                    open = false;
                    i += 1;
                }
            }
        }
        if open {
            self.go(self.left, Goal::Static(self.plan.pc(n)));
        }
    }

    /// The blocks all ways out share.
    fn end(&mut self) {
        self.fb.switch_to_block(self.leave);
        let params = self.fb.block_params(self.leave);
        let (left, pc, exit) = (params[0], params[1], params[2]);
        let off = &self.env.off;
        self.fb.ins().store(flags(), pc, self.cpu, off.link_pc);
        self.fb
            .ins()
            .istore8(flags(), exit, self.cpu, off.link_exit);
        self.fb.ins().return_(&[left]);

        self.fb.switch_to_block(self.stopped);
        let left = self.fb.block_params(self.stopped)[0];
        self.fb.ins().return_(&[left]);
    }

    fn label(&mut self, i: usize) -> Block {
        *self.labels[i].get_or_insert_with(|| {
            let block = self.fb.create_block();
            self.fb.append_block_param(block, I64);
            block
        })
    }

    fn iconst(&mut self, v: u64) -> Value {
        self.fb.ins().iconst(I64, v as i64)
    }

    // ------------------------------------------------------------------
    // Time and cache lines
    // ------------------------------------------------------------------

    /// Cycles of the segment that starts with instruction `i`, and of its
    /// last instruction. It ends with the cache line, at a label, and where
    /// the code does not go on.
    fn segment(&self, i: usize) -> (u32, u32) {
        let plan = &self.plan;
        let cost = |i: usize| match plan.class[i] {
            Class::Plain(cost) => cost,
            Class::Branch(_) => 1,
            Class::Leave | Class::End => 0,
        };
        let (mut total, mut last, mut next) = (0, 0, i);
        if let Some(branch) = self.pending {
            (total, last, next) = (cost(i), cost(i), i + 1);
            if branch.taken.is_none() {
                return (total, last);
            }
        }
        while next < plan.class.len()
            && (next == i || !plan.is_label(next) && !plan.starts_line(next))
        {
            let class = plan.class[next];
            if matches!(class, Class::Leave | Class::End) {
                break;
            }
            last = cost(next);
            total += last;
            next += 1;
            if let Class::Branch(b) = class {
                // The delay slot
                if plan.starts_line(next) {
                    break;
                }
                last = cost(next);
                total += last;
                next += 1;
                if b.test.is_none() {
                    break;
                }
            }
        }
        (total, last)
    }

    /// Instruction `i` starts a segment: look whether its cache line holds
    /// what the code was made from, and whether there is time for the
    /// segment.
    fn start_segment(&mut self, i: usize) {
        debug_assert_eq!(self.rest, 0);
        self.new_line = false;
        let (total, last) = self.segment(i);
        if total == 0 {
            // Goes elsewhere at once.
            return;
        }
        self.rest = total;

        let pc = self.plan.pc(i);
        let id = self.region.ids[(self.plan.base as usize % 32 / 4 + i) / 8];
        let at = self.env.off.ids + 4 * ICache::index(pc) as i32;
        let found = self.fb.ins().load(I32, flags(), self.cpu, at);
        let same = self
            .fb
            .ins()
            .icmp_imm_s(IntCC::Equal, found, i64::from(id as i32));
        let fetch = cold_block(&mut self.fb, 0);
        let fetched = self.fb.create_block();
        let left = self.fb.append_block_param(fetched, I64);
        self.fb
            .ins()
            .brif(same, fetched, &[self.left.into()], fetch, &[]);

        self.fb.switch_to_block(fetch);
        self.store_next();
        let what = self.iconst(pc | u64::from(self.pending.is_some()));
        let id = self.iconst(u64::from(id));
        let new_left = self.call_stub(self.env.fill_stub, what, id);
        self.go_on_unless_stopped(new_left, fetched, &[new_left]);

        // All instructions but the last one have to end before time is up.
        self.fb.switch_to_block(fetched);
        let spare = self.fb.ins().iadd_imm_s(left, -i64::from(total - last + 1));
        let late = self.fb.ins().icmp_imm_s(IntCC::SignedLessThan, spare, 0);
        let too_late = cold_block(&mut self.fb, 0);
        let go = self.fb.create_block();
        self.fb.ins().brif(late, too_late, &[], go, &[]);
        self.fb.switch_to_block(too_late);
        self.leave_at(i, left);

        self.fb.switch_to_block(go);
        self.left = match last {
            1 => spare,
            _ => self.fb.ins().iadd_imm_s(spare, 1 - i64::from(last)),
        };
    }

    /// Cycles left if the segment is left now.
    fn refund(&mut self) -> Value {
        match self.rest {
            0 => self.left,
            rest => self.fb.ins().iadd_imm_s(self.left, i64::from(rest)),
        }
    }

    // ------------------------------------------------------------------
    // Ways out
    // ------------------------------------------------------------------

    /// Leave native code. `pc` is the next instruction.
    fn leave_for(&mut self, left: Value, pc: Value, exit: Exit) {
        let exit = self.iconst(exit as u64);
        self.fb
            .ins()
            .jump(self.leave, &[left.into(), pc.into(), exit.into()]);
    }

    /// Leave native code before instruction `i`.
    fn leave_at(&mut self, i: usize, left: Value) {
        self.store_next();
        let pc = self.iconst(self.plan.pc(i));
        let exit = match self.pending {
            Some(_) => Exit::BeforeDelaySlot,
            None => Exit::Here,
        };
        self.leave_for(left, pc, exit);
    }

    /// In a delay slot, note what comes after it, for the interpreter.
    fn store_next(&mut self) {
        let Some(branch) = self.pending else {
            return;
        };
        let mut next = self.goal(branch.to);
        if let Some(taken) = branch.taken {
            let following = self.iconst(self.plan.pc(branch.slot + 1));
            next = self.fb.ins().select(taken, next, following);
        }
        let at = self.env.off.link_next;
        self.fb.ins().store(flags(), next, self.cpu, at);
    }

    fn goal(&mut self, to: Goal) -> Value {
        match to {
            Goal::Static(pc) => self.iconst(pc),
            Goal::Dynamic(pc) => pc,
        }
    }

    /// Label for `to`, if it is in this region.
    fn inside(&mut self, to: Goal) -> Option<Block> {
        let Goal::Static(pc) = to else {
            return None;
        };
        let i = self.plan.index(pc).filter(|i| self.plan.is_label(*i))?;
        Some(self.label(i))
    }

    /// Jump to `to`, here or in another region.
    fn go(&mut self, left: Value, to: Goal) {
        if let Some(label) = self.inside(to) {
            self.fb.ins().jump(label, &[left.into()]);
            return;
        }
        let at = match to {
            Goal::Static(pc) => self.iconst((self.env.table + 8 * slot(pc as u32)) as u64),
            Goal::Dynamic(pc) => {
                let place = self.fb.ins().ishl_imm_s(pc, 1);
                let place = self.fb.ins().band_imm_s(place, i64::from(TABLE_MASK) << 3);
                let table = self.iconst(self.env.table as u64);
                self.fb.ins().iadd(table, place)
            }
        };
        let code = self.fb.ins().load(I64, flags(), at, 0);
        let pc = self.goal(to);
        self.fb
            .ins()
            .return_call_indirect(self.region_sig, code, &[self.cpu, left, pc]);
    }

    // ------------------------------------------------------------------
    // Branches
    // ------------------------------------------------------------------

    /// Translate the branch at `i` and its delay slot. Returns whether the
    /// code goes on after them.
    fn branch(&mut self, i: usize, b: Branch) -> bool {
        self.rest -= 1;
        let slot = i + 1;
        // With the registers as they are before the delay slot.
        let taken = b.test.map(|test| self.test(test));
        let to = match (self.plan.target(i, b.to), b.to) {
            (Some(pc), _) => Goal::Static(pc),
            (None, To::Register(r)) => match self.constant(r) {
                Some(pc) => Goal::Static(pc),
                None => Goal::Dynamic(self.get(r)),
            },
            (None, _) => unreachable!("only registers hold unknown targets"),
        };
        if let Some(r) = b.link {
            self.set_const(r, self.plan.pc(i + 2));
        }

        let Some(taken) = taken else {
            self.delay_slot(slot, None, to);
            let left = self.refund();
            let itself = matches!(to, Goal::Static(pc) if pc == self.plan.pc(i));
            if itself && self.region.words[slot] == 0 {
                let pc = self.iconst(self.plan.pc(i));
                self.leave_for(left, pc, Exit::IdleLoop);
            } else {
                self.go(left, to);
            }
            self.rest = 0;
            return false;
        };

        if b.likely {
            let run = self.fb.create_block();
            let skip = self.fb.create_block();
            self.fb.ins().brif(taken, run, &[], skip, &[]);
            let before = (self.regs, self.left, self.rest);

            self.fb.switch_to_block(run);
            self.delay_slot(slot, None, to);
            let left = self.refund();
            self.go(left, to);

            self.fb.switch_to_block(skip);
            (self.regs, self.left, self.rest) = before;
            if self.plan.starts_line(slot) {
                // Only the other way got to look at the cache line.
                self.new_line = true;
            } else if let Class::Plain(cost) = self.plan.class[slot] {
                self.rest -= cost;
                self.left = self.fb.ins().iadd_imm_s(self.left, i64::from(cost));
            }
            return true;
        }

        self.delay_slot(slot, Some(taken), to);
        let next = self.fb.create_block();
        if let Some(label) = self.inside(to) {
            let left = self.refund();
            self.fb.ins().brif(taken, label, &[left.into()], next, &[]);
        } else {
            let out = self.fb.create_block();
            self.fb.ins().brif(taken, out, &[], next, &[]);
            self.fb.switch_to_block(out);
            let left = self.refund();
            self.go(left, to);
        }
        self.fb.switch_to_block(next);
        true
    }

    /// Translate instruction `i`, in the delay slot of a branch.
    fn delay_slot(&mut self, i: usize, taken: Option<Value>, to: Goal) {
        self.pending = Some(Pending { slot: i, taken, to });
        if self.plan.starts_line(i) {
            self.start_segment(i);
        }
        if let Class::Plain(cost) = self.plan.class[i] {
            self.plain(i, cost);
        }
        self.pending = None;
    }

    fn test(&mut self, test: Test) -> Value {
        let (cc, r) = match test {
            Test::Equal(s, t) => return self.test_equal(IntCC::Equal, s, t),
            Test::NotEqual(s, t) => return self.test_equal(IntCC::NotEqual, s, t),
            Test::NotPositive(s) => (IntCC::SignedLessThanOrEqual, s),
            Test::Positive(s) => (IntCC::SignedGreaterThan, s),
            Test::Negative(s) => (IntCC::SignedLessThan, s),
            Test::NotNegative(s) => (IntCC::SignedGreaterThanOrEqual, s),
            Test::Fpu(value) => {
                // Also clears the cause bits.
                let at = self.env.off.fcr31;
                let fcr31 = self.fb.ins().load(I32, flags(), self.cpu, at);
                let cleared = self.fb.ins().band_imm_s(fcr31, !0x3_F000);
                self.fb.ins().store(flags(), cleared, self.cpu, at);
                let flag = self.fb.ins().band_imm_s(fcr31, 1 << 23);
                let cc = if value { IntCC::NotEqual } else { IntCC::Equal };
                return self.fb.ins().icmp_imm_s(cc, flag, 0);
            }
        };
        let v = self.get(r);
        self.fb.ins().icmp_imm_s(cc, v, 0)
    }

    fn test_equal(&mut self, cc: IntCC, s: usize, t: usize) -> Value {
        // Comparing the result of a comparison with zero.
        let known = match (s, t) {
            (r, 0) | (0, r) => self.regs[r],
            _ => None,
        };
        if let Some(Known::Compare(c, x, y, _)) = known {
            let c = if cc == IntCC::Equal {
                c.complement()
            } else {
                c
            };
            return self.fb.ins().icmp(c, x, y);
        }
        // A constant goes last.
        let (s, t) = if self.constant(s).is_some() {
            (t, s)
        } else {
            (s, t)
        };
        let (x, y) = (self.get(s), self.get(t));
        self.fb.ins().icmp(cc, x, y)
    }

    // ------------------------------------------------------------------
    // Registers
    // ------------------------------------------------------------------

    fn register_at(&self, r: usize) -> i32 {
        match r {
            HI => self.env.off.hi,
            LO => self.env.off.lo,
            _ => self.env.off.gpr + 8 * r as i32,
        }
    }

    fn constant(&self, r: usize) -> Option<u64> {
        match self.regs[r] {
            _ if r == 0 => Some(0),
            Some(Known::Const(v)) => Some(v),
            _ => None,
        }
    }

    fn get(&mut self, r: usize) -> Value {
        if let Some(v) = self.constant(r) {
            return self.iconst(v);
        }
        match self.regs[r] {
            Some(Known::Value(v) | Known::Compare(_, _, _, v)) => v,
            _ => {
                let at = self.register_at(r);
                let v = self.fb.ins().load(I64, flags(), self.cpu, at);
                self.regs[r] = Some(Known::Value(v));
                v
            }
        }
    }

    /// The low half of a register.
    fn low(&mut self, r: usize) -> Value {
        if let Some(v) = self.constant(r) {
            return self.fb.ins().iconst(I32, i64::from(v as i32));
        }
        let v = self.get(r);
        self.fb.ins().ireduce(I32, v)
    }

    fn set(&mut self, r: usize, v: Value) {
        if r != 0 {
            let at = self.register_at(r);
            self.fb.ins().store(flags(), v, self.cpu, at);
            self.regs[r] = Some(Known::Value(v));
        }
    }

    fn set_const(&mut self, r: usize, v: u64) {
        if r != 0 {
            let c = self.iconst(v);
            self.set(r, c);
            self.regs[r] = Some(Known::Const(v));
        }
    }

    /// Set a register to a 32-bit result.
    fn set_low(&mut self, r: usize, v: Value) {
        let v = self.fb.ins().sextend(I64, v);
        self.set(r, v);
    }

    fn set_compare(&mut self, r: usize, cc: IntCC, x: Value, y: Value) {
        if r != 0 {
            let c = self.fb.ins().icmp(cc, x, y);
            let v = self.fb.ins().uextend(I64, c);
            self.set(r, v);
            self.regs[r] = Some(Known::Compare(cc, x, y, v));
        }
    }

    /// Copy a register.
    fn copy(&mut self, d: usize, s: usize) {
        if d != 0 {
            let v = self.get(s);
            let known = self.constant(s).map(Known::Const).or(self.regs[s]);
            self.set(d, v);
            self.regs[d] = known;
        }
    }

    /// Offset of an FPU register for a transfer of 32 bits, or of all 64.
    /// Without Status.FR an odd register is the upper half of the even one
    /// before it (the host is little-endian).
    fn fpr_at(&self, i: usize, wide: bool) -> i32 {
        let i = i as i32;
        self.env.off.fpr
            + match (self.region.mode, wide) {
                (FpuMode::Half, false) => 8 * (i & !1) + 4 * (i & 1),
                (FpuMode::Half, true) => 8 * (i & !1),
                _ => 8 * i,
            }
    }

    // ------------------------------------------------------------------
    // Helpers
    // ------------------------------------------------------------------

    /// What a helper has to know about instruction `i`, which starts now.
    fn call(&mut self, i: usize, cost: u32) -> (Value, Value) {
        let call = Call {
            w: self.region.words[i],
            rest: self.rest,
            cost,
            delay_slot: self.pending.is_some(),
        };
        let what = self.iconst(call.pack());
        let pc = self.iconst(self.plan.pc(i));
        (what, pc)
    }

    /// Call a stub that keeps all registers. Returns the cycles left.
    fn call_stub(&mut self, stub: usize, what: Value, pc: Value) -> Value {
        let stub = self.iconst(stub as u64);
        self.fb
            .ins()
            .call_indirect(self.stub_sig, stub, &[self.cpu, self.left, what, pc]);
        let at = self.env.off.link_left;
        self.fb.ins().load(I64, flags(), self.cpu, at)
    }

    /// The interpreter executes instruction `i`, on a path that is rarely
    /// taken. Returns the cycles left.
    fn interpret(&mut self, i: usize, cost: u32) -> Value {
        self.store_next();
        let (what, pc) = self.call(i, cost);
        let stub = match Memory::of(self.region.words[i]) {
            Some(op) => self.env.memory_stubs[op as usize],
            None => self.env.instruction_stub,
        };
        self.call_stub(stub, what, pc)
    }

    /// Go on at `next`, unless a helper has stored the state.
    fn go_on_unless_stopped(&mut self, left: Value, next: Block, params: &[Value]) {
        let stopped = self
            .fb
            .ins()
            .icmp_imm_s(IntCC::SignedLessThan, left, STOP_LIMIT);
        let params: Vec<_> = params.iter().map(|v| (*v).into()).collect();
        self.fb
            .ins()
            .brif(stopped, self.stopped, &[left.into()], next, &params);
    }

    /// Let `helper` do instruction `i`.
    fn call_helper(&mut self, i: usize, cost: u32, helper: usize) {
        self.store_next();
        let (what, pc) = self.call(i, cost);
        let helper = self.iconst(helper as u64);
        let call =
            self.fb
                .ins()
                .call_indirect(self.helper_sig, helper, &[self.cpu, self.left, what, pc]);
        self.left = self.fb.inst_results(call)[0];
        // It may have changed registers, and keeping values over the call
        // would cost more than loading them again.
        self.regs = [None; 34];
        let next = self.fb.create_block();
        self.go_on_unless_stopped(self.left, next, &[]);
        self.fb.switch_to_block(next);
    }

    // ------------------------------------------------------------------
    // Instructions
    // ------------------------------------------------------------------

    /// Translate instruction `i`, which is not a branch.
    fn plain(&mut self, i: usize, cost: u32) {
        self.rest -= cost;
        let w = self.region.words[i];
        let (s, t) = (rs(w), rt(w));
        if let Some(access) = Access::decode(w) {
            return self.access(i, cost, access);
        }
        match w >> 26 {
            0x00 => self.special(i, cost),
            0x08 => {
                let x = self.low(s);
                let y = self.fb.ins().iconst(I32, simm(w));
                let sum = self.fb.ins().sadd_overflow(x, y);
                self.set_unless_overflow(i, cost, t, sum);
            }
            // The rest has no other effect than to set a register.
            0x09..=0x0F | 0x19 if t == 0 => {}
            0x09 => match self.constant(s) {
                Some(v) => {
                    let v = (v as i32).wrapping_add(simm(w) as i32);
                    self.set_const(t, v as u64);
                }
                None => {
                    let x = self.low(s);
                    let v = self.fb.ins().iadd_imm_s(x, simm(w));
                    self.set_low(t, v);
                }
            },
            0x0A | 0x0B => {
                let cc = if w >> 26 == 0x0A {
                    IntCC::SignedLessThan
                } else {
                    IntCC::UnsignedLessThan
                };
                let x = self.get(s);
                let y = self.fb.ins().iconst(I64, simm(w));
                self.set_compare(t, cc, x, y);
            }
            0x0C => {
                let x = self.get(s);
                let v = self.fb.ins().band_imm_s(x, uimm(w));
                self.set(t, v);
            }
            0x0D => match self.constant(s) {
                Some(v) => self.set_const(t, v | uimm(w) as u64),
                None => {
                    let x = self.get(s);
                    let v = self.fb.ins().bor_imm_s(x, uimm(w));
                    self.set(t, v);
                }
            },
            0x0E => {
                let x = self.get(s);
                let v = self.fb.ins().bxor_imm_s(x, uimm(w));
                self.set(t, v);
            }
            0x0F => self.set_const(t, (w << 16) as i32 as u64),
            // MFC0 from Status. No time has to be known for it, unlike for
            // Count.
            0x10 if s == 0 && rd(w) == STATUS => {
                if t != 0 {
                    let at = self.env.off.status;
                    let v = self.fb.ins().load(I32, flags(), self.cpu, at);
                    self.set_low(t, v);
                }
            }
            0x10 => self.call_helper(i, cost, self.env.cop0),
            0x11 => self.cop1(i, cost),
            0x2F => self.cache(i, cost),
            0x19 => {
                let x = self.get(s);
                let v = self.fb.ins().iadd_imm_s(x, simm(w));
                self.set(t, v);
            }
            _ => self.call_helper(i, cost, self.env.instruction),
        }
    }

    fn special(&mut self, i: usize, cost: u32) {
        let w = self.region.words[i];
        let (s, t, d) = (rs(w), rt(w), rd(w));
        let op = w & 0x3F;
        match op {
            0x0F => return, // SYNC
            0x11 => return self.copy(HI, s),
            0x13 => return self.copy(LO, s),
            0x18 | 0x19 => return self.multiply(op == 0x18, s, t),
            0x20 | 0x22 => {
                let (x, y) = (self.low(s), self.low(t));
                let result = if op == 0x20 {
                    self.fb.ins().sadd_overflow(x, y)
                } else {
                    self.fb.ins().ssub_overflow(x, y)
                };
                return self.set_unless_overflow(i, cost, d, result);
            }
            0x1A..=0x1F | 0x2C | 0x2E | 0x30..=0x34 | 0x36 => {
                return self.call_helper(i, cost, self.env.instruction);
            }
            // The rest has no other effect than to set a register.
            _ if d == 0 => return,
            0x10 => return self.copy(d, HI),
            0x12 => return self.copy(d, LO),
            // Moves
            0x25 | 0x26 | 0x2D if t == 0 => return self.copy(d, s),
            0x25 | 0x26 | 0x2D if s == 0 => return self.copy(d, t),
            0x2A | 0x2B => {
                let cc = if op == 0x2A {
                    IntCC::SignedLessThan
                } else {
                    IntCC::UnsignedLessThan
                };
                let (x, y) = (self.get(s), self.get(t));
                return self.set_compare(d, cc, x, y);
            }
            _ => {}
        }
        // Results of 32 bits.
        let low = match op {
            0x00 => {
                let x = self.low(t);
                match sa(w) {
                    0 => x,
                    n => self.fb.ins().ishl_imm_s(x, n as i64),
                }
            }
            0x02 => {
                let x = self.low(t);
                match sa(w) {
                    0 => x,
                    n => self.fb.ins().ushr_imm_s(x, n as i64),
                }
            }
            0x03 | 0x07 => {
                // Shifts all 64 bits, then takes the lower half.
                let x = self.get(t);
                let v = if op == 0x03 {
                    self.fb.ins().sshr_imm_s(x, sa(w) as i64)
                } else {
                    let n = self.get(s);
                    let n = self.fb.ins().band_imm_s(n, 31);
                    self.fb.ins().sshr(x, n)
                };
                self.fb.ins().ireduce(I32, v)
            }
            0x04 | 0x06 => {
                let (x, n) = (self.low(t), self.low(s));
                let n = self.fb.ins().band_imm_s(n, 31);
                if op == 0x04 {
                    self.fb.ins().ishl(x, n)
                } else {
                    self.fb.ins().ushr(x, n)
                }
            }
            0x21 if t == 0 => self.low(s),
            0x21 => {
                let (x, y) = (self.low(s), self.low(t));
                self.fb.ins().iadd(x, y)
            }
            0x23 => {
                let (x, y) = (self.low(s), self.low(t));
                self.fb.ins().isub(x, y)
            }
            _ => {
                let v = self.special64(w);
                return self.set(d, v);
            }
        };
        self.set_low(d, low);
    }

    /// The instructions of [`Self::special`] with results of 64 bits.
    fn special64(&mut self, w: u32) -> Value {
        let (s, t) = (rs(w), rt(w));
        match w & 0x3F {
            op @ (0x14 | 0x16 | 0x17) => {
                let (x, n) = (self.get(t), self.get(s));
                let n = self.fb.ins().band_imm_s(n, 63);
                match op {
                    0x14 => self.fb.ins().ishl(x, n),
                    0x16 => self.fb.ins().ushr(x, n),
                    _ => self.fb.ins().sshr(x, n),
                }
            }
            op @ (0x38..=0x3F) => {
                let x = self.get(t);
                let n = sa(w) as i64 + if op >= 0x3C { 32 } else { 0 };
                match op & 3 {
                    0 => self.fb.ins().ishl_imm_s(x, n),
                    2 => self.fb.ins().ushr_imm_s(x, n),
                    _ => self.fb.ins().sshr_imm_s(x, n),
                }
            }
            op => {
                let (x, y) = (self.get(s), self.get(t));
                match op {
                    0x24 => self.fb.ins().band(x, y),
                    0x25 => self.fb.ins().bor(x, y),
                    0x26 => self.fb.ins().bxor(x, y),
                    0x27 => {
                        let v = self.fb.ins().bor(x, y);
                        self.fb.ins().bnot(v)
                    }
                    0x2D => self.fb.ins().iadd(x, y),
                    0x2F => self.fb.ins().isub(x, y),
                    _ => unreachable!("not a plain instruction: {w:08X}"),
                }
            }
        }
    }

    /// Set register `d` to a sum or difference, unless it overflows, which
    /// raises an exception.
    fn set_unless_overflow(&mut self, i: usize, cost: u32, d: usize, result: (Value, Value)) {
        let raise = cold_block(&mut self.fb, 0);
        let next = self.fb.create_block();
        self.fb.ins().brif(result.1, raise, &[], next, &[]);
        self.fb.switch_to_block(raise);
        let left = self.interpret(i, cost);
        self.fb.ins().jump(self.stopped, &[left.into()]);
        self.fb.switch_to_block(next);
        self.set_low(d, result.0);
    }

    /// MULT and MULTU.
    fn multiply(&mut self, signed: bool, s: usize, t: usize) {
        let (x, y) = if signed {
            // The hardware multiplies the 64-bit rs by a 35-bit rt.
            let y = self.get(t);
            let y = self.fb.ins().ishl_imm_s(y, 29);
            (self.get(s), self.fb.ins().sshr_imm_s(y, 29))
        } else {
            let (x, y) = (self.low(s), self.low(t));
            (self.fb.ins().uextend(I64, x), self.fb.ins().uextend(I64, y))
        };
        let product = self.fb.ins().imul(x, y);
        let low = self.fb.ins().ireduce(I32, product);
        self.set_low(LO, low);
        let high = self.fb.ins().sshr_imm_s(product, 32);
        self.set(HI, high);
        self.stall(4);
    }

    /// Note that some of the cycles of an instruction are stalls.
    fn stall(&mut self, cycles: i64) {
        let at = self.env.off.stalled;
        let stalled = self.fb.ins().load(I64, flags(), self.cpu, at);
        let stalled = self.fb.ins().iadd_imm_s(stalled, cycles);
        self.fb.ins().store(flags(), stalled, self.cpu, at);
    }

    /// Load or store: native if the address is in a page that kernel code
    /// has open and the data cache has the line, else the interpreter does
    /// it.
    fn access(&mut self, i: usize, cost: u32, a: Access) {
        let w = self.region.words[i];
        let t = rt(w);
        let size = i64::from(a.ty.bytes());
        let off = &self.env.off;
        let (page_at, dirty_at, data_at) = (off.page, off.dirty, off.data);
        // The line's entry and the data, relative to those of the first line.
        let (line, line_offset, data, data_offset, hit);
        if let Some(base) = self.constant(rs(w)) {
            let vaddr = base.wrapping_add(simm(w) as u64);
            let uncached = (vaddr as u32) >> 29 == 5;
            if uncached || vaddr & (size as u64 - 1) != 0 {
                let helper = match Memory::of(w) {
                    Some(op) => self.env.memory[op as usize],
                    None => self.env.instruction,
                };
                return self.call_helper(i, cost, helper);
            }
            (line, data) = (self.cpu, self.cpu);
            line_offset = vaddr as i32 & 0x1FF0;
            data_offset = vaddr as i32 & 0x1FFF;
            let page = self
                .fb
                .ins()
                .load(I64, flags(), line, page_at + line_offset);
            hit = self
                .fb
                .ins()
                .icmp_imm_s(IntCC::Equal, page, (vaddr & !0xFFF) as i64);
        } else {
            let mut vaddr = self.get(rs(w));
            if simm(w) != 0 {
                vaddr = self.fb.ins().iadd_imm_s(vaddr, simm(w));
            }
            let low = self.fb.ins().ireduce(I32, vaddr);
            let place = self.fb.ins().band_imm_s(low, 0x1FF0);
            let place = self.fb.ins().uextend(I64, place);
            line = self.fb.ins().iadd(self.cpu, place);
            let place = self.fb.ins().band_imm_s(low, 0x1FFF);
            let place = self.fb.ins().uextend(I64, place);
            data = self.fb.ins().iadd(self.cpu, place);
            (line_offset, data_offset) = (0, 0);
            // A misaligned address equals no page.
            let expected = self.fb.ins().band_imm_s(vaddr, !0xFFF | (size - 1));
            let page = self.fb.ins().load(I64, flags(), line, page_at);
            hit = self.fb.ins().icmp(IntCC::Equal, expected, page);
        }

        // Values that later instructions may use again have to be known on
        // both paths.
        let value = (a.store && !a.fpu).then(|| self.get(t));
        let miss = cold_block(&mut self.fb, 0);
        let fast = self.fb.create_block();
        let done = self.fb.create_block();
        let done_left = self.fb.append_block_param(done, I64);
        // A register to load.
        let to = (!a.store && !a.fpu && t != 0).then_some(t);
        let result = to.map(|_| self.fb.append_block_param(done, I64));
        self.fb.ins().brif(hit, fast, &[], miss, &[]);

        self.fb.switch_to_block(fast);
        let mut params = vec![self.left.into()];
        let data_at = data_at + data_offset;
        if a.store {
            let v = match (value, a.ty) {
                (Some(v), I64) => v,
                (Some(v), ty) => self.fb.ins().ireduce(ty, v),
                (None, ty) => {
                    let at = self.fpr_at(t, ty == I64);
                    self.fb.ins().load(ty, flags(), self.cpu, at)
                }
            };
            let v = self.big_endian(v, a.ty);
            self.fb.ins().store(flags(), v, data, data_at);
            let dirty = self.fb.ins().iconst(I8, 1);
            self.fb
                .ins()
                .store(flags(), dirty, line, dirty_at + line_offset);
        } else {
            let v = self.fb.ins().load(a.ty, flags(), data, data_at);
            let v = self.big_endian(v, a.ty);
            if a.fpu {
                // The other half of a 64-bit register keeps its value.
                let at = self.fpr_at(t, a.ty == I64);
                self.fb.ins().store(flags(), v, self.cpu, at);
            } else if let Some(t) = to {
                let v = match a.ty {
                    I64 => v,
                    _ if a.signed => self.fb.ins().sextend(I64, v),
                    _ => self.fb.ins().uextend(I64, v),
                };
                let at = self.register_at(t);
                self.fb.ins().store(flags(), v, self.cpu, at);
                params.push(v.into());
            }
        }
        self.fb.ins().jump(done, &params);

        self.fb.switch_to_block(miss);
        let left = self.interpret(i, cost);
        let mut params = vec![left];
        if let Some(t) = to {
            let at = self.register_at(t);
            params.push(self.fb.ins().load(I64, flags(), self.cpu, at));
        }
        self.go_on_unless_stopped(left, done, &params);

        self.fb.switch_to_block(done);
        self.left = done_left;
        if let (Some(t), Some(v)) = (to, result) {
            self.regs[t] = Some(Known::Value(v));
        }
    }

    /// CACHE for the data cache. Programs go over whole buffers with the
    /// operations for a line that the cache holds, and most often it does
    /// not hold it. That is all native code finds out.
    fn cache(&mut self, i: usize, cost: u32) {
        let w = self.region.words[i];
        if !matches!(rt(w), 0x11 | 0x15 | 0x19) {
            return self.call_helper(i, cost, self.env.memory[Memory::Cache as usize]);
        }
        let mut vaddr = self.get(rs(w));
        if simm(w) != 0 {
            vaddr = self.fb.ins().iadd_imm_s(vaddr, simm(w));
        }
        // An aligned address in KSEG0
        let segment = self.fb.ins().band_imm_s(vaddr, !0x1FFF_FFFF | 3);
        let kseg0 = 0x8000_0000_u32 as i32;
        let kseg0 = self
            .fb
            .ins()
            .icmp_imm_s(IntCC::Equal, segment, i64::from(kseg0));

        let low = self.fb.ins().ireduce(I32, vaddr);
        let place = self.fb.ins().band_imm_s(low, 0x1FF0);
        let place = self.fb.ins().uextend(I64, place);
        let line = self.fb.ins().iadd(self.cpu, place);
        let (tag_at, valid_at) = (self.env.off.tag, self.env.off.valid);
        let tag = self.fb.ins().load(I32, flags(), line, tag_at);
        let page = self.fb.ins().band_imm_s(low, 0x1FFF_F000);
        let other = self.fb.ins().icmp(IntCC::NotEqual, tag, page);
        let valid = self.fb.ins().load(I8, flags(), line, valid_at);
        let invalid = self.fb.ins().icmp_imm_s(IntCC::Equal, valid, 0);
        let absent = self.fb.ins().bor(other, invalid);
        let nothing = self.fb.ins().band(kseg0, absent);

        let present = cold_block(&mut self.fb, 0);
        let done = self.fb.create_block();
        let done_left = self.fb.append_block_param(done, I64);
        self.fb
            .ins()
            .brif(nothing, done, &[self.left.into()], present, &[]);
        self.fb.switch_to_block(present);
        let left = self.interpret(i, cost);
        self.go_on_unless_stopped(left, done, &[left]);
        self.fb.switch_to_block(done);
        self.left = done_left;
    }

    /// Between the host's byte order and that of the data cache.
    fn big_endian(&mut self, v: Value, ty: Type) -> Value {
        match ty {
            I8 => v,
            _ => self.fb.ins().bswap(v),
        }
    }

    /// FPU instructions other than loads, stores and branches.
    fn cop1(&mut self, i: usize, cost: u32) {
        let w = self.region.words[i];
        let (t, fs, fd) = (rt(w), rd(w), sa(w));
        let (at, wide_at) = (self.fpr_at(fs, false), self.fpr_at(fs, true));
        match (rs(w), w & 0x3F) {
            // MFC1, DMFC1
            (0x00 | 0x01, _) if t == 0 => {}
            (0x00, _) => {
                let v = self.fb.ins().load(I32, flags(), self.cpu, at);
                self.set_low(t, v);
            }
            (0x01, _) => {
                let v = self.fb.ins().load(I64, flags(), self.cpu, wide_at);
                self.set(t, v);
            }
            // MTC1, DMTC1
            (0x04, _) => {
                let v = self.low(t);
                self.fb.ins().store(flags(), v, self.cpu, at);
            }
            (0x05, _) => {
                let v = self.get(t);
                self.fb.ins().store(flags(), v, self.cpu, wide_at);
            }
            // MOV.S and MOV.D both move all 64 bits.
            (0x10 | 0x11, 0x06) => {
                let v = self.fb.ins().load(I64, flags(), self.cpu, wide_at);
                let to = self.env.off.fpr + 8 * fd as i32;
                self.fb.ins().store(flags(), v, self.cpu, to);
            }
            _ => {
                let helper = match Quick::of(w) {
                    Some((op, _)) => self.env.quick[op as usize],
                    None => self.env.instruction,
                };
                self.call_helper(i, cost, helper);
            }
        }
    }
}

/// Accesses to the CPU: always valid.
fn flags() -> MemFlagsData {
    MemFlagsData::trusted()
}

/// A block for a rarely taken path, with `params` 64-bit parameters.
fn cold_block(fb: &mut FunctionBuilder, params: usize) -> Block {
    let block = fb.create_block();
    fb.set_cold_block(block);
    for _ in 0..params {
        fb.append_block_param(block, I64);
    }
    block
}
