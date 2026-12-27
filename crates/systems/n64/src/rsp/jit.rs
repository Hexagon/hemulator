//! RSP recompiler: native code for microcode, generated with Cranelift
//! (`jit/translate.rs`, and `jit/vector.rs` for the vector unit).
//!
//! The unit of compilation is a [`Trace`]: blocks of the block engine
//! (`block.rs`) that usually run one after the other. Its function
//! `fn(rsp, clock, place) -> clock` runs whole blocks, as long as there is
//! time for all of a block and nobody has to look at the RSP in between:
//!
//! - It is only entered while no DMA is under way. A write to a COP0 register
//!   that starts one (or halts the RSP) ends native code after the issue.
//! - It leaves a block it has no time for to the block engine, which stops
//!   after exactly the right issue.
//!
//! Traces jump to each other directly, through a table with the code for each
//! [`Place`] (an address and the pipeline's state there), and return to
//! [`Rsp::run_native`] where there is no code yet.
//!
//! Compilation runs on a background thread, so the emulation never waits for
//! it: a block runs in the block engine until its code arrives, with the same
//! results. Code belongs to the contents of IMEM it was made from. Microcode
//! that is swapped in and out is compiled once; when IMEM changes, the table
//! forgets the code that was made from the changed part.

use super::block::{Block, End, Issue, Place, Rest, WordMap};
use super::{Rsp, RspHost};
use crate::rsp::vu::VectorUnit;
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, MemFlagsData, Signature};
use cranelift_codegen::isa::CallConv;
use emu_core::codegen::{CodeSpace, Compiler};
use std::mem::offset_of;
use std::sync::Arc;

mod translate;
mod vector;

/// Longest trace, in instructions (a single block can be a bit longer).
const MAX_WORDS: usize = 192;

/// Traces for the same address and pipeline state that begin with the same
/// block. When there are more, code after it changes a lot, and only the
/// block is compiled.
const MAX_VERSIONS: usize = 4;

/// Size of the dispatch table. Places with the same address and state numbers
/// that are 4 apart share an entry.
const TABLE_SIZE: usize = 4096;

/// Memory for code. When it is nearly full, all code is thrown away, which
/// the unit tests want to happen.
const CODE_SPACE: usize = if cfg!(test) { 4 << 20 } else { 32 << 20 };

/// `(rsp, clock, place, code) -> clock`: run native code.
type Enter = unsafe extern "C" fn(*mut u8, i64, u32, usize) -> i64;

/// Why native code came to an end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Exit {
    /// No code (that can be used) for the next instruction.
    NoCode,
    /// There is no time for all of the next block.
    Short,
    /// The last issue started a DMA or halted the RSP.
    Event,
}

/// What native code and [`Rsp::run_native`] leave for each other.
#[repr(C)]
struct Link {
    /// The next instruction, and the [`Place`] that has the pipeline state
    /// (they only differ when a program jumps to an odd address).
    pc: u32,
    place: u32,
    /// [`Exit::Event`]: units of the last issue, which the DMA unit does not
    /// know of yet.
    charge: u32,
    /// Result of the helpers that keep all registers.
    value: u32,
    exit: Exit,
    host: *mut (dyn RspHost + 'static),
}

// SAFETY: `host` is only used while native code runs, which is within one call. It is
// `NO_HOST` at all other times.
unsafe impl Send for Link {}

/// Stands in for the host when no native code runs.
struct NoHost;

impl RspHost for NoHost {
    fn rdram_read_u32(&mut self, _: u32) -> u32 {
        0
    }
    fn rdram_write_u32(&mut self, _: u32, _: u32) {}
    fn set_sp_interrupt(&mut self, _: bool) {}
    fn dpc_read(&mut self, _: u32, _: &[u8; 4096], _: i64) -> u32 {
        0
    }
    fn dpc_write(&mut self, _: u32, _: u32, _: &[u8; 4096], _: i64) {}
}

const NO_HOST: *mut (dyn RspHost + 'static) = std::ptr::null_mut::<NoHost>();

/// The way on after a block of a trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Follow {
    /// The trace ends.
    Leave,
    /// It goes on after the delay slot, or where the block just ends.
    Next,
    /// It goes on at the target of the branch.
    Target,
}

/// A block of a trace.
struct Part {
    block: Arc<Block>,
    place: Place,
    /// Places after each issue, except the last one.
    after: Vec<Place>,
    /// Numbers of the pipeline states after the last issue: not taken (or no
    /// branch), taken to a PC with bit 2 clear, set.
    states: [u32; 3],
    follow: Follow,
}

/// Blocks to compile.
struct Trace {
    serial: u32,
    parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Code {
    /// Being compiled.
    Requested,
    /// The block engine has to run it.
    None,
    At(usize),
}

/// A trace that has been handed to the compiler.
struct Known {
    serial: u32,
    /// What IMEM has to hold.
    blocks: Vec<Arc<Block>>,
    chunks: u64,
    code: Code,
}

/// Parts of IMEM, 64 bytes each, that `bytes` bytes from `start` touch.
fn chunks(start: u32, bytes: u32) -> u64 {
    let first = start >> 6;
    let last = (start + bytes.max(1) - 1) >> 6;
    (first..=last).fold(0, |mask, n| mask | 1 << (n & 63))
}

/// Entry of the dispatch table for a place.
const fn slot(place: u32) -> usize {
    place as usize % TABLE_SIZE
}

/// Native code of an RSP.
pub(super) struct Native {
    link: Link,
    on: bool,
    /// The code to run at each place, [`Stubs::miss`] where there is none.
    /// Code checks that it was made for the place it is entered at.
    table: Box<[usize]>,
    /// The place each entry is for, and the parts of IMEM its code is from.
    owners: Box<[(Place, u64)]>,
    /// The entries in use.
    linked: Vec<u16>,
    known: WordMap<Place, Vec<Known>>,
    serial: u32,
    /// Started when there is something to compile.
    compiler: Option<Compiler<Trace, (Place, u32)>>,
    stubs: Option<Stubs>,
    /// Copy of what [`Stubs`] has (0 before).
    miss: usize,
}

impl Native {
    pub(super) fn new(on: bool) -> Self {
        Self {
            link: Link {
                pc: 0,
                place: 0,
                charge: 0,
                value: 0,
                exit: Exit::NoCode,
                host: NO_HOST,
            },
            on,
            table: vec![0; TABLE_SIZE].into_boxed_slice(),
            owners: vec![(Place(0), 0); TABLE_SIZE].into_boxed_slice(),
            linked: Vec::new(),
            known: WordMap::default(),
            serial: 0,
            compiler: None,
            stubs: None,
            miss: 0,
        }
    }

    pub(super) fn is_on(&self) -> bool {
        self.on
    }

    /// `bytes` bytes of IMEM from `start` have changed.
    pub(super) fn imem_changed(&mut self, start: u32, bytes: u32) {
        let changed = chunks(start & 0xFFF, bytes);
        let (table, owners, miss) = (&mut self.table, &self.owners, self.miss);
        self.linked.retain(|i| {
            let i = usize::from(*i);
            let keep = owners[i].1 & changed == 0;
            if !keep {
                table[i] = miss;
            }
            keep
        });
    }

    /// Code for `place` with what IMEM holds.
    #[inline]
    fn find(&mut self, place: Place, imem: &[u8; 4096]) -> Option<usize> {
        let i = slot(place.0);
        if self.table[i] != self.miss && self.owners[i].0 == place {
            return Some(self.table[i]);
        }
        let (code, chunks) = self.known.get(&place)?.iter().find_map(|k| match k.code {
            Code::At(code) if k.matches(imem) => Some((code, k.chunks)),
            _ => None,
        })?;
        if self.table[i] == self.miss {
            self.linked.push(i as u16);
        }
        self.table[i] = code;
        self.owners[i] = (place, chunks);
        Some(code)
    }

    /// Take over code the compiler has finished; `wait`: all that was
    /// requested.
    fn collect(&mut self, wait: bool) {
        let Some(compiler) = self.compiler.as_mut().filter(|c| c.has_result(wait)) else {
            return;
        };
        while let Some(((place, serial), code)) = compiler.result(wait) {
            let known = self.known.get_mut(&place);
            if let Some(k) = known.and_then(|k| k.iter_mut().find(|k| k.serial == serial)) {
                k.code = code.map_or(Code::None, Code::At);
            }
        }
    }

    fn start(&mut self) -> Option<()> {
        let stubs = Stubs::new()?;
        let env = Env {
            host: stubs.host,
            table: self.table.as_ptr() as usize,
            stubs: stubs.helpers,
        };
        let compiler = Compiler::start("rsp-jit", CODE_SPACE, move |space, trace: Trace| {
            let done = (trace.parts[0].place, trace.serial);
            let function = space.define(trace_signature(), |fb, config| {
                translate::translate(fb, &env, &trace.parts, config);
            });
            (done, function)
        })?;
        self.miss = stubs.miss;
        self.table.fill(self.miss);
        self.stubs = Some(stubs);
        self.compiler = Some(compiler);
        Some(())
    }

    fn request(&mut self, parts: Vec<Part>) {
        if self.compiler.is_none() && self.start().is_none() {
            // Not on this host.
            self.on = false;
        }
        let Some(compiler) = self.compiler.as_mut() else {
            return;
        };
        if compiler.is_full() {
            // Nothing may point to the old code when the compiler frees it.
            self.table.fill(self.miss);
            self.linked.clear();
            self.known.clear();
            compiler.reset();
        }
        self.serial = self.serial.wrapping_add(1);
        let blocks: Vec<_> = parts.iter().map(|p| Arc::clone(&p.block)).collect();
        self.known.entry(parts[0].place).or_default().push(Known {
            serial: self.serial,
            chunks: blocks
                .iter()
                .fold(0, |mask, b| mask | chunks(b.pc, 4 * b.words.len() as u32)),
            blocks,
            code: Code::Requested,
        });
        compiler.request(Trace {
            serial: self.serial,
            parts,
        });
    }

    /// Traces that native code can be entered with (for tests).
    #[cfg(test)]
    pub(super) fn compiled(&self) -> usize {
        self.known
            .values()
            .flatten()
            .filter(|k| matches!(k.code, Code::At(_)))
            .count()
    }
}

impl Known {
    fn matches(&self, imem: &[u8; 4096]) -> bool {
        self.blocks.iter().all(|b| b.matches(imem))
    }
}

impl Rsp {
    /// Run native code from `place`, where the RSP is.
    pub(super) fn run_native(&mut self, mut place: Place, host: &mut dyn RspHost) -> Rest {
        self.native.collect(cfg!(test));
        loop {
            let Some(code) = self.native.find(place, &self.imem) else {
                return Rest::NoCode(place);
            };
            let Some(enter) = self.native.stubs.as_ref().map(|s| s.enter) else {
                return Rest::NoCode(place);
            };
            // SAFETY: the lifetime of `host` is erased for the duration of
            // the call only; native code and helpers do not keep it.
            let host_ptr: *mut (dyn RspHost + '_) = &mut *host;
            self.native.link.host = unsafe {
                std::mem::transmute::<*mut (dyn RspHost + '_), *mut (dyn RspHost + 'static)>(
                    host_ptr,
                )
            };
            let clock = self.clock;
            let rsp = std::ptr::from_mut(self).cast::<u8>();
            // SAFETY: finished code for this place and what IMEM holds; only
            // native code and its helpers use the RSP until it returns.
            self.clock = unsafe { enter(rsp, clock, place.0, code) };
            self.native.link.host = NO_HOST;

            let link = &self.native.link;
            place = Place(link.place);
            self.pc = link.pc;
            self.branch.set_pc(link.pc);
            self.pipeline = self.blocks.states.pipeline(place);
            match link.exit {
                Exit::Event => {
                    let charge = link.charge;
                    self.dma_step(charge, host);
                    return Rest::Unknown;
                }
                _ if self.clock <= 0 || self.pc & 3 != 0 => return Rest::Unknown,
                Exit::Short => return Rest::NoTime(place),
                Exit::NoCode => {}
            }
        }
    }

    /// Have the code at `place`, which starts with `block`, compiled.
    pub(super) fn request_native(&mut self, place: Place, block: &Arc<Block>) {
        let known = self.native.known.get(&place).map_or(&[][..], |k| &k[..]);
        let same_start = |k: &&Known| k.blocks[0].words == block.words;
        if known.iter().any(|k| k.matches(&self.imem)) {
            return;
        }
        let max_words = if known.iter().filter(same_start).count() < MAX_VERSIONS {
            MAX_WORDS
        } else {
            0
        };
        let mut parts = vec![self.part(place, Arc::clone(block))];
        let mut words = block.words.len();
        while let Some(next) = self.next_part(&parts) {
            words += next.block.words.len();
            if words > max_words {
                break;
            }
            parts.push(next);
        }
        let n = parts.len();
        parts[n - 1].follow = Follow::Leave;
        self.native.request(parts);
    }

    /// The block most likely to run after the last one of a trace.
    fn next_part(&mut self, parts: &[Part]) -> Option<Part> {
        let last = &parts[parts.len() - 1];
        let place = match last.follow {
            Follow::Leave => return None,
            Follow::Next => Place::new(last.block.end_pc(), last.states[0]),
            Follow::Target => last.target(translate::target(&last.block)?),
        };
        if parts.iter().any(|p| p.place.pc() == place.pc()) {
            return None;
        }
        let pipeline = self.blocks.states.pipeline(place);
        let block = Block::build(&self.imem, place.pc(), pipeline, false)?;
        (!block.odd).then(|| self.part(place, Arc::new(block)))
    }

    fn part(&mut self, place: Place, block: Arc<Block>) -> Part {
        let states = &mut self.blocks.states;
        let after = block.issues[1..]
            .iter()
            .map(|i: &Issue| Place::new(i.pc, states.number(&i.before, false)))
            .collect();
        let states = match &block.end {
            End::Plain(p) => [states.number(p, false); 3],
            End::DelaySlot { after, .. } => (*after).map(|p| states.number(&p, false)),
        };
        let follow = translate::follow(&block, self.blocks.usually_taken(place));
        Part {
            block,
            place,
            after,
            states,
            follow,
        }
    }
}

impl Part {
    /// The target `pc` of the branch, with the pipeline state there.
    fn target(&self, pc: u32) -> Place {
        Place::new(pc, self.states[if pc & 4 != 0 { 2 } else { 1 }])
    }
}

/// `(rsp, clock, place) -> clock`. The calling convention allows a trace to
/// jump to the next one in place of returning.
fn trace_signature() -> Signature {
    let mut s = Signature::new(CallConv::Tail);
    s.params = [types::I64, types::I64, types::I32]
        .map(AbiParam::new)
        .to_vec();
    s.returns.push(AbiParam::new(types::I64));
    s
}

/// `(rsp, a, b, c) -> value`: a helper.
fn helper_signature(host: CallConv) -> Signature {
    let mut s = Signature::new(host);
    s.params = [types::I64, types::I32, types::I32, types::I32]
        .map(AbiParam::new)
        .to_vec();
    s.returns.push(AbiParam::new(types::I32));
    s
}

/// A helper that keeps all registers. It cannot have a result, which is in
/// [`Link::value`].
fn stub_signature() -> Signature {
    let mut s = helper_signature(CallConv::PreserveAll);
    s.returns.clear();
    s
}

/// `(rsp, register, value, clock) -> value`: [`cop0`].
fn cop0_signature(host: CallConv) -> Signature {
    let mut s = helper_signature(host);
    s.params[3] = AbiParam::new(types::I64);
    s
}

/// Helpers for paths that are rarely taken, where the code around the call
/// wants to keep its registers.
#[derive(Clone, Copy)]
struct Helpers {
    load: usize,
    store: usize,
    vector: usize,
    vector_load: usize,
    vector_store: usize,
}

/// The bits of hand-made code around the traces.
struct Stubs {
    /// Holds their code.
    _space: CodeSpace,
    host: CallConv,
    /// Saves the registers the host's calling convention wants saved and
    /// jumps to a trace.
    enter: Enter,
    /// Stands in for a trace where there is none: ends native code.
    miss: usize,
    helpers: Helpers,
}

impl Stubs {
    fn new() -> Option<Self> {
        let mut space = CodeSpace::new(1 << 16)?;
        let host = space.convention()?;
        let flags = MemFlagsData::trusted();
        let link = |field: usize| at(offset_of!(Rsp, native) + offset_of!(Native, link) + field);

        let mut signature = Signature::new(host);
        signature.params = [types::I64, types::I64, types::I32, types::I64]
            .map(AbiParam::new)
            .to_vec();
        signature.returns.push(AbiParam::new(types::I64));
        let enter = space.define_stub(signature, |fb, p| {
            let trace = fb.import_signature(trace_signature());
            let rsp = fb.ins().iadd_imm_s(p[0], BASE as i64);
            let call = fb.ins().call_indirect(trace, p[3], &[rsp, p[1], p[2]]);
            let clock = fb.inst_results(call)[0];
            fb.ins().return_(&[clock]);
        })?;
        let miss = space.define_stub(trace_signature(), |fb, p| {
            let (rsp, clock, place) = (p[0], p[1], p[2]);
            let word = fb.ins().band_imm_s(place, 0x3FF);
            let pc = fb.ins().ishl_imm_s(word, 2);
            fb.ins().store(flags, pc, rsp, link(offset_of!(Link, pc)));
            fb.ins()
                .store(flags, place, rsp, link(offset_of!(Link, place)));
            let exit = fb.ins().iconst(types::I8, Exit::NoCode as i64);
            fb.ins()
                .store(flags, exit, rsp, link(offset_of!(Link, exit)));
            fb.ins().return_(&[clock]);
        })?;
        let mut keep_registers = |helper: Helper| {
            space.define_stub(stub_signature(), |fb, p| {
                let sig = fb.import_signature(helper_signature(host));
                let f = fb.ins().iconst(types::I64, helper as usize as i64);
                let call = fb.ins().call_indirect(sig, f, p);
                let value = fb.inst_results(call)[0];
                fb.ins()
                    .store(flags, value, p[0], link(offset_of!(Link, value)));
                fb.ins().return_(&[]);
            })
        };
        let helpers = [
            keep_registers(load)?,
            keep_registers(store)?,
            keep_registers(vector)?,
            keep_registers(vector_load)?,
            keep_registers(vector_store)?,
        ];
        if !space.finish() {
            return None;
        }
        // SAFETY: finished code with the signature of `Enter`.
        let enter = unsafe { std::mem::transmute::<usize, Enter>(space.address(enter)?) };
        Some(Self {
            host,
            enter,
            miss: space.address(miss)?,
            helpers: Helpers {
                load: space.address(helpers[0])?,
                store: space.address(helpers[1])?,
                vector: space.address(helpers[2])?,
                vector_load: space.address(helpers[3])?,
                vector_store: space.address(helpers[4])?,
            },
            _space: space,
        })
    }
}

/// What the translation needs to know.
struct Env {
    /// Calling convention of the helpers.
    host: CallConv,
    /// Address of [`Native::table`].
    table: usize,
    stubs: Helpers,
}

/// Native code addresses the RSP relative to this place in it: the registers
/// are within reach of short instructions.
const BASE: usize = offset_of!(Rsp, r) + 128;

/// Offset of a field from [`BASE`].
const fn at(offset: usize) -> i32 {
    offset as i32 - BASE as i32
}

/// Offset of a field of the vector unit.
const fn vu(offset: usize) -> i32 {
    at(offset_of!(Rsp, vu) + offset)
}

type Helper = unsafe extern "C" fn(*mut u8, u32, u32, u32) -> u32;

/// The RSP native code was entered with.
///
/// # Safety
///
/// `rsp` must be what native code passes on, and nothing else may use the RSP
/// meanwhile.
#[inline(always)]
unsafe fn rsp_at<'a>(rsp: *mut u8) -> &'a mut Rsp {
    &mut *rsp.sub(BASE).cast()
}

/// MFC0 (`register` 0..15: returns the value) and MTC0 (16..31: returns
/// whether the RSP is halted now), `clock` units behind the CPU.
unsafe extern "C" fn cop0(rsp: *mut u8, register: u32, value: u32, clock: i64) -> u32 {
    let rsp = rsp_at(rsp);
    let host = &mut *rsp.native.link.host;
    rsp.clock = clock;
    if register < 16 {
        return rsp.mfc0(register, host);
    }
    rsp.mtc0(register & 15, value, host);
    u32::from(rsp.status.halted)
}

/// BREAK.
unsafe extern "C" fn halt(rsp: *mut u8, op: u32, _: u32, _: u32) -> u32 {
    let rsp = rsp_at(rsp);
    let host = &mut *rsp.native.link.host;
    rsp.execute(op, host);
    0
}

/// Scalar load that wraps around the end of DMEM.
unsafe extern "C" fn load(rsp: *mut u8, op: u32, address: u32, _: u32) -> u32 {
    let rsp = rsp_at(rsp);
    match op >> 26 {
        0x21 => rsp.load_half(address) as i16 as i32 as u32,
        0x25 => u32::from(rsp.load_half(address)),
        _ => rsp.load_word(address),
    }
}

/// Scalar store that wraps around the end of DMEM.
unsafe extern "C" fn store(rsp: *mut u8, op: u32, address: u32, value: u32) -> u32 {
    let rsp = rsp_at(rsp);
    let bytes = value.to_be_bytes();
    let first = if op >> 26 == 0x29 { 2 } else { 0 };
    for (i, b) in bytes[first..].iter().enumerate() {
        rsp.dmem_write(address.wrapping_add(i as u32), *b);
    }
    0
}

/// A vector instruction that is left to the interpreter.
unsafe extern "C" fn vector(rsp: *mut u8, op: u32, _: u32, _: u32) -> u32 {
    rsp_at(rsp).vu.execute(op);
    0
}

/// LWC2 and SWC2 that are left to the interpreter.
unsafe extern "C" fn vector_load(rsp: *mut u8, op: u32, base: u32, _: u32) -> u32 {
    let rsp = rsp_at(rsp);
    rsp.vu.load(op, base, &rsp.dmem);
    0
}

unsafe extern "C" fn vector_store(rsp: *mut u8, op: u32, base: u32, _: u32) -> u32 {
    let rsp = rsp_at(rsp);
    rsp.vu.store(op, base, &mut rsp.dmem);
    0
}

/// [`VectorUnit::divide`].
unsafe extern "C" fn divide(rsp: *mut u8, op: u32, element: u32, _: u32) -> u32 {
    u32::from(VectorUnit::divide(&mut rsp_at(rsp).vu, op, element as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_cover_what_they_touch() {
        assert_eq!(chunks(0, 4), 1);
        assert_eq!(chunks(60, 4), 1);
        assert_eq!(chunks(60, 8), 3);
        assert_eq!(chunks(4092, 8), 1 << 63 | 1);
        assert_eq!(chunks(0, 4096), u64::MAX);
    }
}
