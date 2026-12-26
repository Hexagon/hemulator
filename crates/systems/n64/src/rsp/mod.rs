//! RSP (Reality Signal Processor), low-level emulation.
//!
//! The RSP is the RCP's programmable coprocessor: a MIPS-like 32-bit scalar
//! unit (SU) with 4 KiB IMEM/DMEM and an 8-lane 16-bit vector unit (VU,
//! COP2). Games upload their own microcode (graphics, audio, ...), which is
//! executed here instruction by instruction.
//!
//! Modelled:
//! - Scalar unit with delay slots, all valid opcodes and the documented
//!   behaviour of invalid SPECIAL opcodes.
//! - Vector unit (`vu.rs`): every computational opcode, the divide unit and
//!   all LWC2/SWC2 forms with their wrap-around quirks.
//! - Pipeline timing (`decoder.rs`): load-use and vector stalls, taken-branch
//!   penalty and SU/VU dual issue, so RSP time advances like hardware.
//! - SP DMA engine with pending/current register sets, length/count/skip and
//!   transfer timing; SP status, signals, semaphore and SP_PC.
//! - COP0 access to SP and DP (RDP command) registers.
//!
//! There are three ways to run a program, with the same results: the
//! interpreter here, which works out the timing of every instruction when it
//! comes to it, the block engine (`block.rs`), which does that only once, and
//! the recompiler (`jit.rs`) for what runs often.
//!
//! Timing units: one RSP cycle is 3 units, one VR4300 cycle 2 units
//! (RSP 62.5 MHz, CPU 93.75 MHz).
//!
//! References:
//! - n64brew wiki: "Reality Signal Processor", "RSP CPU", "RSP Vector Unit"
//! - ares N64 core (ISC licence), `n64/rsp`: behavioural reference
//! - n64-systemtest (lemmy-64): RSP and SP test suites used for verification

mod block;
pub mod decoder;
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
mod jit;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
#[path = "jit_stub.rs"]
mod jit;
pub mod vu;

use decoder::{decode, OpInfo, BRANCH, BYPASS, LOAD, STORE, VNOP_GROUP};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use vu::VectorUnit;

/// Access from the RSP to the rest of the RCP. `behind` is by how many timing
/// units the RSP is behind the CPU (see [`Rsp::run`]) at an access to the RDP.
pub trait RspHost {
    fn rdram_read_u32(&mut self, addr: u32) -> u32;
    fn rdram_write_u32(&mut self, addr: u32, val: u32);
    /// Raise (`true`) or lower the SP interrupt in MI.
    fn set_sp_interrupt(&mut self, level: bool);
    /// Read a DP command register (0..7).
    fn dpc_read(&mut self, reg: u32, dmem: &[u8; 4096], behind: i64) -> u32;
    /// Write a DP command register (0..7).
    fn dpc_write(&mut self, reg: u32, val: u32, dmem: &[u8; 4096], behind: i64);
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
struct DmaRegs {
    /// IMEM (true) or DMEM.
    imem: bool,
    pbus_address: u32,
    dram_address: u32,
    length: u32,
    skip: u32,
    count: u32,
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
struct Dma {
    pending: DmaRegs,
    current: DmaRegs,
    busy_read: bool,
    busy_write: bool,
    full_read: bool,
    full_write: bool,
    /// Time until the current row completes (negative = remaining units).
    clock: i64,
    /// Bytes of the current row already moved.
    #[serde(default)]
    row_done: u32,
}

/// Timing units per 8 bytes of DMA (one RCP clock).
const DMA_UNITS_PER_DWORD: i64 = 3;

impl Dma {
    fn busy(&self) -> bool {
        self.busy_read || self.busy_write
    }
    fn full(&self) -> bool {
        self.full_read || self.full_write
    }
    /// Bytes in a row.
    fn row_bytes(&self) -> u32 {
        self.current.length + 8
    }
    /// Bytes of the current row the time so far is enough for.
    fn row_due(&self) -> u32 {
        let row = i64::from(self.row_bytes());
        let elapsed = row / 8 * DMA_UNITS_PER_DWORD + self.clock;
        (elapsed / DMA_UNITS_PER_DWORD * 8).clamp(0, row) as u32
    }
    /// SP memory address the transfer has come to. Microcode polls it to
    /// start on the first part of a row while the rest is on its way.
    fn pbus_position(&self) -> u32 {
        let ahead = if self.busy() {
            self.row_due() - self.row_done
        } else {
            0
        };
        (self.current.pbus_address + ahead) & 0xFFF
    }
}

const DELAY_SLOT: u32 = 1 << 1;

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
struct Branch {
    pc: u32,
    next_pc: u32,
    state: u32,
    nstate: u32,
}

impl Branch {
    fn set_pc(&mut self, a: u32) {
        self.pc = a & 0xFFF;
        self.next_pc = (a + 4) & 0xFFF;
        self.state = 0;
        self.nstate = 0;
    }
    fn begin(&mut self) {
        self.nstate = 0;
        self.pc = self.next_pc;
        self.next_pc = (self.pc + 4) & 0xFFF;
    }
    fn end(&mut self) {
        self.state = self.nstate;
    }
    fn take(&mut self, a: u32) {
        self.next_pc = a & 0xFFF;
        self.nstate |= DELAY_SLOT | 1;
    }
    fn in_delay_slot(&self) -> bool {
        self.state & DELAY_SLOT != 0
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Stage {
    load: bool,
    r_write: u32,
    v_write: u32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Current {
    stage: Stage,
    store: bool,
    branch: bool,
    r_read: u32,
    v_read: u32,
}

/// RSP pipeline model (ares `RSP::Pipeline`).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Pipeline {
    clocks: u32,
    single_issue: bool,
    previous: [Stage; 3],
    current: Current,
}

impl Pipeline {
    fn begin(&mut self) {
        self.clocks = 0;
    }

    fn end(&mut self) {
        let r = self.current.r_read;
        let v = self.current.v_read;
        self.read_gpr(r);
        self.read_vr(v);
        if self.current.store {
            while self.previous[1].load {
                self.stall();
            }
        }
        self.single_issue = self.current.branch;
        self.previous[2] = self.previous[1];
        self.previous[1] = self.previous[0];
        self.previous[0] = self.current.stage;
        self.current = Current::default();
        self.clocks += 3;
    }

    fn stall(&mut self) {
        self.previous[2] = self.previous[1];
        self.previous[1] = self.previous[0];
        self.previous[0] = Stage::default();
        self.clocks += 3;
    }

    fn issue(&mut self, op: &OpInfo) {
        let c = &mut self.current;
        c.r_read |= op.r_use;
        if op.flags & BYPASS == 0 {
            c.stage.r_write |= op.r_def & !1;
        }
        c.v_read |= op.v_use;
        c.stage.v_write |= op.v_def;
        c.stage.load |= op.flags & LOAD != 0;
        c.store |= op.flags & STORE != 0;
        c.branch |= op.flags & BRANCH != 0;
    }

    fn read_gpr(&mut self, mask: u32) {
        if mask & self.previous[0].r_write != 0 {
            self.stall();
            self.stall();
        } else if mask & self.previous[1].r_write != 0 {
            self.stall();
        }
    }

    fn read_vr(&mut self, mask: u32) {
        if mask & self.previous[0].v_write != 0 {
            self.stall();
            self.stall();
            self.stall();
        } else if mask & self.previous[1].v_write != 0 {
            self.stall();
            self.stall();
        } else if mask & self.previous[2].v_write != 0 {
            self.stall();
        }
    }
}

fn can_dual_issue(op0: &OpInfo, op1: &OpInfo) -> bool {
    op0.vector() != op1.vector()
        && op0.v_def & (op1.v_use | op1.v_def) == 0
        && op0.vc_def & (op1.vc_use | op1.vc_def) == 0
        && !(((op0.flags | !op1.flags) & VNOP_GROUP != 0) && (op0.v_def & op1.vfake != 0))
}

/// SP status flags.
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
struct Status {
    halted: bool,
    broken: bool,
    full: bool,
    single_step: bool,
    interrupt_on_break: bool,
    signal: u8,
    semaphore: Cell<bool>,
}

/// State of the [`Rsp`] in a save state. Translated blocks and decoded
/// instructions are not part of it.
#[derive(Serialize, Deserialize)]
pub struct RspState {
    #[serde(with = "emu_core::serde_state::blob_array")]
    dmem: Box<[u8; 4096]>,
    #[serde(with = "emu_core::serde_state::blob_array")]
    imem: Box<[u8; 4096]>,
    r: [u32; 32],
    pc: u32,
    branch: Branch,
    vu: VectorUnit,
    pipeline: Pipeline,
    dma: Dma,
    status: Status,
    clock: i64,
}

/// The RSP: memories, scalar unit, vector unit, DMA engine and status.
pub struct Rsp {
    dmem: Box<[u8; 4096]>,
    imem: Box<[u8; 4096]>,
    /// Decode cache per IMEM word, keyed by the opcode itself so IMEM
    /// writes need no invalidation.
    decoded: Box<[(u32, OpInfo); 1024]>,
    /// Scalar unit registers.
    pub r: [u32; 32],
    /// Address of the next instruction.
    pc: u32,
    branch: Branch,
    pub vu: VectorUnit,
    pipeline: Pipeline,
    dma: Dma,
    status: Status,
    /// Time budget in units (positive = RSP is behind the CPU).
    clock: i64,
    /// Bumped on every IMEM write (validates cached blocks).
    imem_gen: u64,
    /// Blocks with precomputed pipeline timing (see `block.rs`).
    blocks: block::BlockCache,
    /// Run through the block engine (default) or the plain interpreter
    /// (`HEMU_N64_RSP_INTERP=1`, for comparisons).
    use_blocks: bool,
    /// The recompiler (off with `HEMU_N64_RSP_JIT=0`).
    native: jit::Native,
}

impl Default for Rsp {
    fn default() -> Self {
        Self::new()
    }
}

impl Rsp {
    pub fn new() -> Self {
        let mut rsp = Self {
            dmem: Box::new([0; 4096]),
            imem: Box::new([0; 4096]),
            decoded: Box::new([(0, decode(0)); 1024]),
            r: [0; 32],
            pc: 0,
            branch: Branch::default(),
            vu: VectorUnit::new(),
            pipeline: Pipeline::default(),
            dma: Dma::default(),
            status: Status::default(),
            clock: 0,
            imem_gen: 0,
            blocks: block::BlockCache::new(),
            use_blocks: std::env::var_os("HEMU_N64_RSP_INTERP").is_none(),
            native: jit::Native::new(std::env::var("HEMU_N64_RSP_JIT").as_deref() != Ok("0")),
        };
        rsp.reset();
        rsp
    }

    /// Whether blocks that run often are run by the recompiler (false: the
    /// host is unsupported or it was disabled).
    pub fn jit_active(&self) -> bool {
        self.use_blocks && self.native.is_on()
    }

    /// `bytes` bytes of IMEM from `start` have changed.
    fn imem_changed(&mut self, start: u32, bytes: u32) {
        self.imem_gen += 1;
        self.native.imem_changed(start, bytes);
    }

    /// Power-on state.
    pub fn reset(&mut self) {
        self.dmem.fill(0);
        self.imem.fill(0);
        self.imem_changed(0, 4096);
        self.blocks.jumped();
        self.r = [0; 32];
        self.pc = 0;
        self.branch.set_pc(0);
        self.vu.reset();
        self.pipeline = Pipeline::default();
        self.dma = Dma::default();
        self.status = Status {
            halted: true,
            ..Status::default()
        };
        self.clock = 0;
    }

    pub fn save_state(&self) -> RspState {
        RspState {
            dmem: self.dmem.clone(),
            imem: self.imem.clone(),
            r: self.r,
            pc: self.pc,
            branch: self.branch,
            vu: self.vu.clone(),
            pipeline: self.pipeline,
            dma: self.dma,
            status: self.status.clone(),
            clock: self.clock,
        }
    }

    pub fn load_state(&mut self, state: RspState) {
        self.dmem = state.dmem;
        self.imem = state.imem;
        self.imem_changed(0, 4096);
        self.blocks.jumped();
        self.r = state.r;
        self.pc = state.pc & 0xFFF;
        self.branch = state.branch;
        self.vu = state.vu;
        self.pipeline = state.pipeline;
        self.dma = state.dma;
        self.status = state.status;
        self.clock = state.clock;
    }

    // ------------------------------------------------------------------
    // Memories (CPU side)

    pub fn dmem(&self) -> &[u8; 4096] {
        &self.dmem
    }

    pub fn read_dmem(&self, offset: u32) -> u8 {
        self.dmem[(offset & 0xFFF) as usize]
    }

    pub fn write_dmem(&mut self, offset: u32, value: u8) {
        self.dmem[(offset & 0xFFF) as usize] = value;
    }

    pub fn read_imem(&self, offset: u32) -> u8 {
        self.imem[(offset & 0xFFF) as usize]
    }

    pub fn write_imem(&mut self, offset: u32, value: u8) {
        self.imem[(offset & 0xFFF) as usize] = value;
        self.imem_changed(offset, 1);
    }

    fn word(mem: &[u8; 4096], offset: u32) -> u32 {
        let o = (offset & 0xFFC) as usize;
        u32::from_be_bytes([mem[o], mem[o + 1], mem[o + 2], mem[o + 3]])
    }

    fn set_word(mem: &mut [u8; 4096], offset: u32, value: u32) {
        let o = (offset & 0xFFC) as usize;
        mem[o..o + 4].copy_from_slice(&value.to_be_bytes());
    }

    pub fn read_dmem_word(&self, offset: u32) -> u32 {
        Self::word(&self.dmem, offset)
    }

    pub fn write_dmem_word(&mut self, offset: u32, value: u32) {
        Self::set_word(&mut self.dmem, offset, value)
    }

    pub fn read_imem_word(&self, offset: u32) -> u32 {
        Self::word(&self.imem, offset)
    }

    pub fn write_imem_word(&mut self, offset: u32, value: u32) {
        Self::set_word(&mut self.imem, offset, value);
        self.imem_changed(offset, 4);
    }

    // ------------------------------------------------------------------
    // SP registers

    pub fn is_halted(&self) -> bool {
        self.status.halted
    }

    /// Executing instructions or moving data.
    pub fn is_working(&self) -> bool {
        !self.status.halted || self.dma.busy()
    }

    /// Current SU program counter.
    pub fn pc(&self) -> u32 {
        self.pc
    }

    /// SP_STATUS value.
    pub fn status_word(&self) -> u32 {
        let s = &self.status;
        s.halted as u32
            | (s.broken as u32) << 1
            | (self.dma.busy() as u32) << 2
            | (self.dma.full() as u32) << 3
            | (s.full as u32) << 4
            | (s.single_step as u32) << 5
            | (s.interrupt_on_break as u32) << 6
            | (s.signal as u32) << 7
    }

    /// Read SP register `offset` (byte offset 0x00..0x1C).
    /// Reading SP_SEMAPHORE sets the semaphore.
    pub fn read_register(&self, offset: u32) -> u32 {
        let c = &self.dma.current;
        match (offset & 0x1F) >> 2 {
            0 => self.dma.pbus_position() | (c.imem as u32) << 12,
            1 => c.dram_address,
            2 | 3 => c.length | c.count << 12 | c.skip << 20,
            4 => self.status_word(),
            5 => self.dma.full() as u32,
            6 => self.dma.busy() as u32,
            _ => {
                let v = self.status.semaphore.get();
                self.status.semaphore.set(true);
                v as u32
            }
        }
    }

    /// Write SP register `offset`. Returns the SP interrupt change requested
    /// by an SP_STATUS write (`Some(true)` raise, `Some(false)` lower).
    pub fn write_register(&mut self, offset: u32, data: u32) -> Option<bool> {
        let mut irq = None;
        match (offset & 0x1F) >> 2 {
            0 => {
                self.dma.pending.pbus_address = data & 0xFF8;
                self.dma.pending.imem = data & 0x1000 != 0;
            }
            1 => self.dma.pending.dram_address = data & 0xFF_FFF8,
            2 | 3 => {
                let p = &mut self.dma.pending;
                p.length = data & 0xFF8;
                p.count = data >> 12 & 0xFF;
                p.skip = data >> 20 & 0xFF8;
                let read = (offset & 0x1F) >> 2 == 2;
                self.dma.full_read = read;
                self.dma.full_write = !read;
                self.dma_transfer_start();
            }
            4 => {
                let b = |n: u32| data >> n & 1 != 0;
                let s = &mut self.status;
                if b(0) && !b(1) {
                    s.halted = false;
                }
                if b(1) && !b(0) {
                    s.halted = true;
                }
                if b(2) {
                    s.broken = false;
                }
                if b(3) && !b(4) {
                    irq = Some(false);
                }
                if b(4) && !b(3) {
                    irq = Some(true);
                }
                if b(5) && !b(6) {
                    s.single_step = false;
                }
                if b(6) && !b(5) {
                    s.single_step = true;
                }
                if b(7) && !b(8) {
                    s.interrupt_on_break = false;
                }
                if b(8) && !b(7) {
                    s.interrupt_on_break = true;
                }
                for n in 0..8 {
                    let clr = b(9 + 2 * n);
                    let set = b(10 + 2 * n);
                    if clr && !set {
                        s.signal &= !(1 << n);
                    }
                    if set && !clr {
                        s.signal |= 1 << n;
                    }
                }
            }
            7 => self.status.semaphore.set(false),
            _ => {} // SP_DMA_FULL / SP_DMA_BUSY are read-only
        }
        irq
    }

    /// SP_PC read (0x0408_0000).
    pub fn read_pc_register(&self) -> u32 {
        // While running the value is undefined on hardware; report the PC.
        self.pc & 0xFFC
    }

    /// SP_PC write.
    pub fn write_pc_register(&mut self, data: u32) {
        self.pc = data & 0xFFC;
        self.branch.set_pc(self.pc);
        self.blocks.jumped();
    }

    // ------------------------------------------------------------------
    // DMA

    fn dma_queue(&mut self) {
        self.dma.clock = -(i64::from(self.dma.row_bytes() / 8) * DMA_UNITS_PER_DWORD);
        self.dma.row_done = 0;
    }

    fn dma_transfer_start(&mut self) {
        if self.dma.busy() || !self.dma.full() {
            return;
        }
        self.dma.current = self.dma.pending;
        self.dma.busy_read = self.dma.full_read;
        self.dma.busy_write = self.dma.full_write;
        self.dma.full_read = false;
        self.dma.full_write = false;
        self.dma_queue();
    }

    fn dma_step(&mut self, clocks: u32, host: &mut dyn RspHost) {
        if !self.dma.busy() {
            return;
        }
        self.dma.clock += clocks as i64;
        while self.dma.busy() {
            let carry = self.dma.clock;
            // Code arrives a row at a time: every change to IMEM makes the
            // block engine check its blocks again.
            let to_imem = self.dma.current.imem && self.dma.busy_read;
            if carry >= 0 || !to_imem {
                self.dma_move(self.dma.row_due(), host);
            }
            if carry < 0 {
                break;
            }
            self.dma_row_end();
            if self.dma.busy() {
                self.dma.clock += carry;
            }
        }
    }

    /// Move the current row up to its byte `end`.
    fn dma_move(&mut self, end: u32, host: &mut dyn RspHost) {
        if self.dma.current.imem && self.dma.busy_read {
            let bytes = end.saturating_sub(self.dma.row_done);
            self.imem_changed(self.dma.current.pbus_address, bytes);
        }
        let c = &mut self.dma.current;
        let mem = if c.imem {
            &mut self.imem
        } else {
            &mut self.dmem
        };
        while self.dma.row_done < end {
            for half in [0u32, 4] {
                let dram = (c.dram_address + half) & 0xFF_FFFF;
                let pbus = (c.pbus_address + half) & 0xFFF;
                if self.dma.busy_read {
                    let v = host.rdram_read_u32(dram);
                    Self::set_word(mem, pbus, v);
                } else {
                    host.rdram_write_u32(dram, Self::word(mem, pbus));
                }
            }
            c.dram_address = (c.dram_address + 8) & 0xFF_FFFF;
            c.pbus_address = (c.pbus_address + 8) & 0xFFF;
            self.dma.row_done += 8;
        }
    }

    /// The current row is complete: go on with the next row or transfer.
    fn dma_row_end(&mut self) {
        let c = &mut self.dma.current;
        if c.count > 0 {
            c.count -= 1;
            c.dram_address = (c.dram_address + c.skip) & 0xFF_FFFF;
            self.dma_queue();
        } else {
            self.dma.busy_read = false;
            self.dma.busy_write = false;
            self.dma.current.length = 0xFF8;
            self.dma_transfer_start();
        }
    }

    // ------------------------------------------------------------------
    // Execution

    /// Advance the RSP by `units` (CPU cycles * 2), executing instructions
    /// while it is running and progressing DMA in any case.
    pub fn run(&mut self, units: u32, host: &mut dyn RspHost) {
        self.clock += units as i64;
        if self.use_blocks {
            self.run_blocks(host);
            return;
        }
        while self.clock > 0 {
            let used = if self.status.halted {
                self.clock as u32
            } else {
                self.instruction(host)
            };
            self.clock -= used as i64;
            self.dma_step(used, host);
        }
    }

    /// Execute one issue cycle (one or two instructions). Returns units used.
    fn instruction(&mut self, host: &mut dyn RspHost) -> u32 {
        let op0 = Self::word(&self.imem, self.pc);
        self.branch.begin();
        self.pipeline.begin();
        let info0 = self.decode_cached(self.pc, op0);
        self.pipeline.issue(&info0);
        self.execute(op0, host);

        if !self.pipeline.single_issue && !info0.branch() {
            let op1 = Self::word(&self.imem, self.pc + 4);
            let info1 = self.decode_cached(self.pc + 4, op1);
            if can_dual_issue(&info0, &info1) {
                self.epilogue();
                self.branch.begin();
                self.pipeline.issue(&info1);
                self.execute(op1, host);
            }
        }

        self.pipeline.end();
        self.epilogue();
        self.pipeline.clocks
    }

    #[inline]
    fn decode_cached(&mut self, pc: u32, op: u32) -> OpInfo {
        let e = &mut self.decoded[((pc >> 2) & 0x3FF) as usize];
        if e.0 != op {
            *e = (op, decode(op));
        }
        e.1
    }

    fn epilogue(&mut self) {
        self.r[0] = 0;
        if self.branch.in_delay_slot() {
            self.pipeline.stall();
            if self.branch.pc & 4 != 0 {
                self.pipeline.single_issue = true;
            }
        }
        self.branch.end();
        self.pc = self.branch.pc;
    }

    #[inline]
    fn dmem_read(&self, a: u32) -> u8 {
        self.dmem[(a & 0xFFF) as usize]
    }

    #[inline]
    fn dmem_write(&mut self, a: u32, v: u8) {
        self.dmem[(a & 0xFFF) as usize] = v;
    }

    fn execute(&mut self, op: u32, host: &mut dyn RspHost) {
        let rs = (op >> 21 & 31) as usize;
        let rt = (op >> 16 & 31) as usize;
        let rd = (op >> 11 & 31) as usize;
        let sa = op >> 6 & 31;
        let imm = op as u16 as i16 as i32 as u32;
        let pc = self.pc;
        let target = pc.wrapping_add(4).wrapping_add(imm << 2);
        let s = self.r[rs];
        let t = self.r[rt];
        match op >> 26 {
            0x00 => match op & 0x3F {
                0x00 => self.r[rd] = t << sa,
                0x02 => self.r[rd] = t >> sa,
                0x03 => self.r[rd] = ((t as i32) >> sa) as u32,
                0x04 => self.r[rd] = t << (s & 31),
                0x06 => self.r[rd] = t >> (s & 31),
                0x07 => self.r[rd] = ((t as i32) >> (s & 31)) as u32,
                0x08 => self.branch.take(s),
                0x09 => {
                    self.branch.take(s);
                    self.r[rd] = (pc + 8) & 0xFFF;
                }
                0x0D => {
                    self.status.halted = true;
                    self.status.broken = true;
                    if self.status.interrupt_on_break {
                        host.set_sp_interrupt(true);
                    }
                }
                0x20 | 0x21 => self.r[rd] = s.wrapping_add(t),
                0x22 | 0x23 => self.r[rd] = s.wrapping_sub(t),
                0x24 => self.r[rd] = s & t,
                0x25 => self.r[rd] = s | t,
                0x26 => self.r[rd] = s ^ t,
                0x27 => self.r[rd] = !(s | t),
                0x2A => self.r[rd] = ((s as i32) < (t as i32)) as u32,
                0x2B => self.r[rd] = (s < t) as u32,
                // Invalid SPECIAL opcodes behave like SRLV rd, rs, rs.
                _ => self.r[rd] = s >> (s & 31),
            },
            0x01 => {
                let taken = match rt {
                    0x00 | 0x10 => (s as i32) < 0,
                    0x01 | 0x11 => (s as i32) >= 0,
                    _ => return,
                };
                if taken {
                    self.branch.take(target);
                }
                if rt & 0x10 != 0 {
                    self.r[31] = (pc + 8) & 0xFFF;
                }
            }
            0x02 => self.branch.take((op & 0x03FF_FFFF) << 2),
            0x03 => {
                self.r[31] = (pc + 8) & 0xFFF;
                self.branch.take((op & 0x03FF_FFFF) << 2);
            }
            0x04 if s == t => self.branch.take(target),
            0x05 if s != t => self.branch.take(target),
            0x06 if (s as i32) <= 0 => self.branch.take(target),
            0x07 if (s as i32) > 0 => self.branch.take(target),
            0x08 | 0x09 => self.r[rt] = s.wrapping_add(imm),
            0x0A => self.r[rt] = ((s as i32) < imm as i32) as u32,
            0x0B => self.r[rt] = (s < imm) as u32,
            0x0C => self.r[rt] = s & (op & 0xFFFF),
            0x0D => self.r[rt] = s | (op & 0xFFFF),
            0x0E => self.r[rt] = s ^ (op & 0xFFFF),
            0x0F => self.r[rt] = (op & 0xFFFF) << 16,
            0x10 => match rs {
                0x00 => {
                    let v = self.mfc0(rd as u32, host);
                    if rt != 0 {
                        self.r[rt] = v;
                    }
                }
                0x04 => self.mtc0(rd as u32, t, host),
                _ => {}
            },
            0x12 => match rs {
                0x00 => self.r[rt] = self.vu.mfc2(rd, op >> 7 & 15),
                0x02 => self.r[rt] = self.vu.cfc2(rd as u32),
                0x04 => self.vu.mtc2(rd, op >> 7 & 15, t),
                0x06 => self.vu.ctc2(rd as u32, t),
                0x10..=0x1F => self.vu.execute(op),
                _ => {}
            },
            0x20 => self.r[rt] = self.dmem_read(s.wrapping_add(imm)) as i8 as i32 as u32,
            0x21 => self.r[rt] = self.load_half(s.wrapping_add(imm)) as i16 as i32 as u32,
            0x23 | 0x27 => self.r[rt] = self.load_word(s.wrapping_add(imm)),
            0x24 => self.r[rt] = self.dmem_read(s.wrapping_add(imm)) as u32,
            0x25 => self.r[rt] = self.load_half(s.wrapping_add(imm)) as u32,
            0x28 => self.dmem_write(s.wrapping_add(imm), t as u8),
            0x29 => {
                let a = s.wrapping_add(imm);
                self.dmem_write(a, (t >> 8) as u8);
                self.dmem_write(a.wrapping_add(1), t as u8);
            }
            0x2B => {
                let a = s.wrapping_add(imm);
                for (i, b) in t.to_be_bytes().iter().enumerate() {
                    self.dmem_write(a.wrapping_add(i as u32), *b);
                }
            }
            0x32 => self.vu.load(op, s, &self.dmem),
            0x3A => self.vu.store(op, s, &mut self.dmem),
            _ => {} // invalid opcodes are ignored
        }
    }

    fn load_half(&self, a: u32) -> u16 {
        (self.dmem_read(a) as u16) << 8 | self.dmem_read(a.wrapping_add(1)) as u16
    }

    fn load_word(&self, a: u32) -> u32 {
        (self.load_half(a) as u32) << 16 | self.load_half(a.wrapping_add(2)) as u32
    }

    fn mfc0(&mut self, rd: u32, host: &mut dyn RspHost) -> u32 {
        if rd & 8 == 0 {
            self.read_register((rd & 7) << 2)
        } else {
            host.dpc_read(rd & 7, &self.dmem, self.clock)
        }
    }

    fn mtc0(&mut self, rd: u32, value: u32, host: &mut dyn RspHost) {
        if rd & 8 == 0 {
            if let Some(level) = self.write_register((rd & 7) << 2, value) {
                host.set_sp_interrupt(level);
            }
        } else {
            host.dpc_write(rd & 7, value, &self.dmem, self.clock);
        }
    }
}

// TODO: SP single-step mode (SP_STATUS bit 5) is stored but not executed:
// the RSP should halt after each instruction while it is set.

#[cfg(test)]
mod fuzz;
#[cfg(test)]
mod tests;
